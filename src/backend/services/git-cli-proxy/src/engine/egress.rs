use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::Instant;

use crate::engine::runner::HEAVY_OP_TIMEOUT;
use crate::engine::url::{is_allowlisted, is_pod_or_metadata_address, permitted_host};

const SOCKS_VERSION: u8 = 5;
const NO_AUTHENTICATION: u8 = 0;
const NO_ACCEPTABLE_METHOD: u8 = 0xff;
const CONNECT: u8 = 1;
const ADDRESS_V4: u8 = 1;
const ADDRESS_NAME: u8 = 3;
const ADDRESS_V6: u8 = 4;
const SUCCEEDED: u8 = 0;
const NOT_ALLOWED: u8 = 2;
const HOST_UNREACHABLE: u8 = 4;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const DIAL_TIMEOUT: Duration = Duration::from_secs(30);
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5);
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

#[derive(Debug)]
pub struct EgressGuard {
    address: SocketAddr,
}

impl EgressGuard {
    pub async fn start(allowed_hosts: Vec<String>) -> io::Result<Self> {
        Self::start_with(allowed_hosts, SystemResolver).await
    }

    pub(crate) async fn start_with<R: Resolve>(
        allowed_hosts: Vec<String>,
        resolver: R,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        tokio::spawn(serve(listener, allowed_hosts.into(), Arc::new(resolver)));
        Ok(Self { address })
    }

    // SAFETY: `socks5h` hands the guard the name, so git never resolves one
    // itself and has no second answer a rebinding server could change.
    #[must_use]
    pub fn proxy_url(&self) -> String {
        format!("socks5h://{}", self.address)
    }
}

pub(crate) trait Resolve: Send + Sync + 'static {
    fn lookup(&self, name: &str) -> impl Future<Output = io::Result<Vec<IpAddr>>> + Send;
}

#[derive(Debug)]
struct SystemResolver;

impl Resolve for SystemResolver {
    async fn lookup(&self, name: &str) -> io::Result<Vec<IpAddr>> {
        let addresses = tokio::net::lookup_host((name, 0)).await?;
        Ok(addresses.map(|address| address.ip()).collect())
    }
}

#[derive(Debug)]
struct Destination {
    host: String,
    port: u16,
}

async fn serve<R: Resolve>(listener: TcpListener, allowed: Arc<[String]>, resolver: Arc<R>) {
    loop {
        let client = match listener.accept().await {
            Ok((client, _)) => client,
            Err(e) => {
                tracing::warn!(error = %e, "the egress guard could not accept a connection");
                tokio::time::sleep(ACCEPT_BACKOFF).await;
                continue;
            }
        };
        let allowed = Arc::clone(&allowed);
        let resolver = Arc::clone(&resolver);
        tokio::spawn(async move {
            if let Err(e) = relay(client, &allowed, resolver.as_ref()).await {
                tracing::debug!(error = %e, "an egress connection ended with an error");
            }
        });
    }
}

async fn relay<R: Resolve>(
    mut client: TcpStream,
    allowed: &[String],
    resolver: &R,
) -> io::Result<()> {
    let retired_at = Instant::now() + HEAVY_OP_TIMEOUT;
    let destination =
        tokio::time::timeout(HANDSHAKE_TIMEOUT, read_destination(&mut client)).await??;

    let dial_deadline = Instant::now() + DIAL_TIMEOUT;
    let resolving = resolve(&destination.host, resolver);
    let Ok(Ok(answer)) = tokio::time::timeout_at(dial_deadline, resolving).await else {
        tracing::warn!(host = %destination.host, "the name of a git origin did not resolve");
        return reply(&mut client, HOST_UNREACHABLE).await;
    };
    let Some(addresses) = judge(&destination.host, answer, allowed) else {
        tracing::warn!(host = %destination.host, port = destination.port,
            "refused a git connection to an internal destination");
        return reply(&mut client, NOT_ALLOWED).await;
    };

    let targets: Vec<SocketAddr> = addresses
        .into_iter()
        .map(|address| SocketAddr::new(address, destination.port))
        .collect();
    let Some(origin) = dial(&targets, dial_deadline, TcpStream::connect).await else {
        tracing::warn!(host = %destination.host, port = destination.port,
            "no address of a git origin accepted a connection");
        return reply(&mut client, HOST_UNREACHABLE).await;
    };
    reply(&mut client, SUCCEEDED).await?;
    tokio::time::timeout_at(retired_at, splice(client, origin)).await?
}

// INVARIANT: the relay ends when git closes its side, or at the heavy budget if the
// origin has stopped reading; an origin that closes first loses git no bytes.
async fn splice(mut client: TcpStream, mut origin: TcpStream) -> io::Result<()> {
    let (mut client_read, mut client_write) = client.split();
    let (mut origin_read, mut origin_write) = origin.split();
    let download = async {
        tokio::io::copy(&mut origin_read, &mut client_write).await?;
        client_write.shutdown().await
    };
    tokio::select! {
        uploaded = tokio::io::copy(&mut client_read, &mut origin_write) => uploaded.map(drop),
        Err(e) = download => Err(e),
    }
}

async fn dial<C, F>(
    targets: &[SocketAddr],
    deadline: Instant,
    connect: impl Fn(SocketAddr) -> F,
) -> Option<C>
where
    F: Future<Output = io::Result<C>>,
{
    let (last, fallbacks) = targets.split_last()?;
    for (index, &target) in fallbacks.iter().enumerate() {
        let untried = u32::try_from(targets.len() - index).unwrap_or(u32::MAX);
        let share = deadline.saturating_duration_since(Instant::now()) / untried;
        let attempt = tokio::time::timeout(share.min(ATTEMPT_TIMEOUT), connect(target));
        if let Ok(Ok(origin)) = attempt.await {
            return Some(origin);
        }
    }
    tokio::time::timeout_at(deadline, connect(*last))
        .await
        .ok()?
        .ok()
}

async fn resolve<R: Resolve>(host: &str, resolver: &R) -> io::Result<Vec<IpAddr>> {
    match host.parse::<IpAddr>() {
        Ok(address) => Ok(vec![address]),
        Err(_) => resolver.lookup(host).await,
    }
}

fn judge(host: &str, resolved: Vec<IpAddr>, allowed: &[String]) -> Option<Vec<IpAddr>> {
    if is_allowlisted(host, allowed) {
        return Some(resolved);
    }
    let permitted = permitted_host(host, allowed)
        && !resolved.is_empty()
        && !resolved.iter().copied().any(is_pod_or_metadata_address);
    permitted.then_some(resolved)
}

async fn read_destination(client: &mut TcpStream) -> io::Result<Destination> {
    let mut greeting = [0u8; 2];
    client.read_exact(&mut greeting).await?;
    let [version, method_count] = greeting;
    let mut methods = vec![0u8; usize::from(method_count)];
    client.read_exact(&mut methods).await?;
    if version != SOCKS_VERSION || !methods.contains(&NO_AUTHENTICATION) {
        client
            .write_all(&[SOCKS_VERSION, NO_ACCEPTABLE_METHOD])
            .await?;
        return Err(malformed(
            "the client offers no SOCKS5 method the guard speaks",
        ));
    }
    client
        .write_all(&[SOCKS_VERSION, NO_AUTHENTICATION])
        .await?;

    let mut request = [0u8; 4];
    client.read_exact(&mut request).await?;
    let [version, command, _reserved, address_type] = request;
    if version != SOCKS_VERSION || command != CONNECT {
        return Err(malformed("the guard relays only SOCKS5 CONNECT"));
    }
    let host = match address_type {
        ADDRESS_V4 => {
            let mut octets = [0u8; 4];
            client.read_exact(&mut octets).await?;
            Ipv4Addr::from(octets).to_string()
        }
        ADDRESS_V6 => {
            let mut octets = [0u8; 16];
            client.read_exact(&mut octets).await?;
            Ipv6Addr::from(octets).to_string()
        }
        ADDRESS_NAME => {
            let length = client.read_u8().await?;
            let mut name = vec![0u8; usize::from(length)];
            client.read_exact(&mut name).await?;
            String::from_utf8(name).map_err(|_| malformed("the destination name is not UTF-8"))?
        }
        _ => return Err(malformed("unknown SOCKS5 address type")),
    };
    let port = client.read_u16().await?;
    Ok(Destination { host, port })
}

async fn reply(client: &mut TcpStream, status: u8) -> io::Result<()> {
    client
        .write_all(&[SOCKS_VERSION, status, 0, ADDRESS_V4, 0, 0, 0, 0, 0, 0])
        .await
}

fn malformed(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::sync::Notify;
    use tokio::task::JoinHandle;

    use super::*;
    use crate::engine::runner::{GitError, GitRunner};

    type R = Result<(), Box<dyn std::error::Error>>;

    const NOT_FOUND: &str =
        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

    struct Stub(Vec<(&'static str, IpAddr)>);

    impl Resolve for Stub {
        fn lookup(&self, name: &str) -> impl Future<Output = io::Result<Vec<IpAddr>>> + Send {
            let answer: Vec<IpAddr> = self
                .0
                .iter()
                .filter(|(stubbed, _)| *stubbed == name)
                .map(|(_, address)| *address)
                .collect();
            std::future::ready(if answer.is_empty() {
                Err(io::ErrorKind::NotFound.into())
            } else {
                Ok(answer)
            })
        }
    }

    struct Unanswered(Arc<Notify>);

    impl Resolve for Unanswered {
        async fn lookup(&self, _name: &str) -> io::Result<Vec<IpAddr>> {
            self.0.notify_one();
            std::future::pending().await
        }
    }

    fn ip(raw: &str) -> IpAddr {
        raw.parse()
            .unwrap_or_else(|e| panic!("test address {raw:?}: {e}"))
    }

    async fn http_origin(response: String) -> io::Result<(u16, Arc<AtomicUsize>)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        let reached = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&reached);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                counter.fetch_add(1, Ordering::SeqCst);
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request).await;
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
        Ok((port, reached))
    }

    async fn silent_origin() -> io::Result<u16> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        tokio::spawn(async move {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut request = Vec::new();
            let _ = stream.read_to_end(&mut request).await;
            std::future::pending::<()>().await;
        });
        Ok(port)
    }

    async fn closed_port() -> io::Result<u16> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        drop(listener);
        Ok(port)
    }

    async fn open_relay(
        allowed: &[&str],
        resolver: impl Resolve,
    ) -> io::Result<(TcpStream, JoinHandle<io::Result<()>>)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let git = TcpStream::connect(listener.local_addr()?).await?;
        let (accepted, _) = listener.accept().await?;
        let allowed: Vec<String> = allowed.iter().map(|host| (*host).to_owned()).collect();
        let relay = tokio::spawn(async move { relay(accepted, &allowed, &resolver).await });
        Ok((git, relay))
    }

    async fn request(git: &mut TcpStream, address: &[u8], port: u16) -> io::Result<()> {
        git.write_all(&[SOCKS_VERSION, 1, NO_AUTHENTICATION])
            .await?;
        let mut method = [0u8; 2];
        git.read_exact(&mut method).await?;
        git.write_all(&connect_request(address, port)).await
    }

    fn connect_request(address: &[u8], port: u16) -> Vec<u8> {
        [&[SOCKS_VERSION, CONNECT, 0], address, &port.to_be_bytes()].concat()
    }

    async fn reply_status(git: &mut TcpStream) -> io::Result<u8> {
        let mut reply = [0u8; 10];
        git.read_exact(&mut reply).await?;
        Ok(reply[1])
    }

    fn by_name(name: &str) -> Vec<u8> {
        let length = u8::try_from(name.len()).unwrap_or_else(|e| panic!("test name {name:?}: {e}"));
        [&[ADDRESS_NAME, length], name.as_bytes()].concat()
    }

    fn origin_stub() -> Stub {
        Stub(vec![("origin.example", ip("127.0.0.1"))])
    }

    #[test]
    fn dials_only_what_every_resolved_address_permits() {
        let allowed = ["git.corp.example", "fd00:0::1", "10.20.0.5"].map(str::to_owned);
        let public = ip("140.82.112.3");
        let cases = [
            (
                "public name, public answer",
                "github.com",
                vec![public],
                true,
            ),
            (
                "public name, loopback answer",
                "wildcard.example",
                vec![ip("127.0.0.1")],
                false,
            ),
            (
                "public name, IPv6 link-local answer",
                "link-local.example",
                vec![ip("fe80::1")],
                false,
            ),
            (
                "public name, unspecified answer",
                "zero.example",
                vec![ip("0.0.0.0")],
                false,
            ),
            (
                "public name, IPv4-mapped loopback answer",
                "mapped.example",
                vec![ip("::ffff:127.0.0.1")],
                false,
            ),
            (
                "public name, one loopback address among public ones",
                "mixed.example",
                vec![public, ip("127.0.0.1")],
                false,
            ),
            ("public name, no answer", "empty.example", vec![], false),
            (
                "public name, private-network answers beside a public one",
                "git.self-hosted.example",
                vec![ip("10.20.0.6"), ip("fd00::2"), public],
                true,
            ),
            (
                "cluster service name, public answer",
                "clickhouse",
                vec![public],
                false,
            ),
            (
                "allowlisted name in another case, loopback answer",
                "GIT.corp.example.",
                vec![ip("127.0.0.1")],
                true,
            ),
            (
                "allowlisted IPv6 address in canonical form",
                "fd00::1",
                vec![ip("fd00::1")],
                true,
            ),
            (
                "private literal not allowlisted",
                "10.20.0.6",
                vec![ip("10.20.0.6")],
                false,
            ),
            (
                "loopback literal",
                "127.0.0.1",
                vec![ip("127.0.0.1")],
                false,
            ),
            ("public literal", "140.82.112.3", vec![public], true),
        ];
        let misjudged: Vec<&str> = cases
            .iter()
            .filter(|(_, host, resolved, dialed)| {
                judge(host, resolved.clone(), &allowed).is_some() != *dialed
            })
            .map(|(name, ..)| *name)
            .collect();
        assert!(misjudged.is_empty(), "misjudged: {misjudged:?}");

        assert_eq!(
            judge("github.com", vec![public], &[]),
            Some(vec![public]),
            "the guard must dial exactly the addresses it judged"
        );
    }

    #[test]
    fn a_git_server_on_a_private_network_needs_no_allowlist_entry() {
        let refused: Vec<IpAddr> = [
            "10.20.0.5",
            "172.20.0.5",
            "192.168.1.10",
            "100.64.0.1",
            "fd00::1",
            "::ffff:10.20.0.5",
        ]
        .map(ip)
        .into_iter()
        .filter(|&address| judge("git.self-hosted.example", vec![address], &[]).is_none())
        .collect();

        assert!(
            refused.is_empty(),
            "self-hosted git servers live on private networks, so a name resolving there \
             must be dialed with an empty allowlist; refused: {refused:?}"
        );
    }

    #[test]
    fn a_name_resolving_to_a_cloud_metadata_service_is_never_dialed() {
        let dialed: Vec<IpAddr> = [
            "169.254.169.254",
            "fd00:ec2::254",
            "fd20:ce::254",
            "100.100.100.200",
            "::ffff:100.100.100.200",
            "64:ff9b::a9fe:a9fe",
            "64:ff9b::6464:64c8",
            "64:ff9b:1::a9fe:a9fe",
            "2002:a9fe:a9fe::",
            "::a9fe:a9fe",
        ]
        .map(ip)
        .into_iter()
        .filter(|&address| judge("metadata.example", vec![address], &[]).is_some())
        .collect();

        assert!(dialed.is_empty(), "must be refused: {dialed:?}");
    }

    #[tokio::test]
    async fn a_name_that_resolves_to_an_internal_address_is_never_dialed() -> R {
        let (port, reached) = http_origin(NOT_FOUND.to_owned()).await?;
        let guard = EgressGuard::start_with(
            Vec::new(),
            Stub(vec![("wildcard.example", ip("127.0.0.1"))]),
        )
        .await?;
        let runner = GitRunner::guarded_by(&guard);

        let url = format!("http://wildcard.example:{port}/a.git");
        let listed = runner.run(None, &["ls-remote", &url], None).await;

        assert!(listed.is_err(), "ls-remote must fail: {listed:?}");
        assert_eq!(
            reached.load(Ordering::SeqCst),
            0,
            "git reached a loopback listener through a name that resolves to it"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_redirect_to_an_internal_address_is_never_followed() -> R {
        let (internal_port, internal) = http_origin(NOT_FOUND.to_owned()).await?;
        let redirect = format!(
            "HTTP/1.1 302 Found\r\n\
             Location: http://127.0.0.1:{internal_port}/a.git/info/refs?service=git-upload-pack\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let (origin_port, origin) = http_origin(redirect).await?;
        let guard = EgressGuard::start_with(
            vec!["git.allowed.example".to_owned()],
            Stub(vec![("git.allowed.example", ip("127.0.0.1"))]),
        )
        .await?;
        let runner = GitRunner::guarded_by(&guard);

        let url = format!("http://git.allowed.example:{origin_port}/a.git");
        let listed = runner.run(None, &["ls-remote", &url], None).await;

        assert!(listed.is_err(), "ls-remote must fail: {listed:?}");
        assert!(
            origin.load(Ordering::SeqCst) > 0,
            "git must reach the allowlisted origin through the guard, by a name only the guard resolves"
        );
        assert_eq!(
            internal.load(Ordering::SeqCst),
            0,
            "git followed the redirect to a loopback address"
        );
        Ok(())
    }

    #[tokio::test]
    async fn git_reports_an_origin_it_cannot_reach_as_unreachable() -> R {
        let (listening, _) = http_origin(NOT_FOUND.to_owned()).await?;
        let closed = closed_port().await?;
        let refusing = EgressGuard::start_with(
            Vec::new(),
            Stub(vec![("internal.example", ip("127.0.0.1"))]),
        )
        .await?;
        let allowing = EgressGuard::start_with(
            vec!["git.allowed.example".to_owned()],
            Stub(vec![("git.allowed.example", ip("127.0.0.1"))]),
        )
        .await?;

        let cases = [
            (
                "refused by the guard",
                GitRunner::guarded_by(&refusing),
                format!("http://internal.example:{listening}/a.git"),
            ),
            (
                "a name that does not resolve",
                GitRunner::guarded_by(&allowing),
                "http://unknown.example/a.git".to_owned(),
            ),
            (
                "a closed port behind the guard",
                GitRunner::guarded_by(&allowing),
                format!("http://git.allowed.example:{closed}/a.git"),
            ),
            (
                "a closed port without the guard",
                GitRunner::new(),
                format!("http://127.0.0.1:{closed}/a.git"),
            ),
        ];
        for (label, runner, url) in cases {
            let listed = runner.run(None, &["ls-remote", &url], None).await;
            assert!(
                matches!(listed, Err(GitError::OriginUnreachable(_))),
                "{label}: {listed:?}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_relay_ends_when_git_closes_its_side() -> R {
        let origin_port = silent_origin().await?;
        let (mut git, relay) = open_relay(&["origin.example"], origin_stub()).await?;
        request(&mut git, &by_name("origin.example"), origin_port).await?;
        assert_eq!(reply_status(&mut git).await?, SUCCEEDED);

        git.write_all(b"GET /a.git/info/refs HTTP/1.1\r\n\r\n")
            .await?;
        drop(git);

        let ended = tokio::time::timeout(Duration::from_secs(5), relay).await;
        assert!(
            ended.is_ok(),
            "the relay outlived git's side of it while the origin stayed open"
        );
        Ok(())
    }

    #[tokio::test]
    async fn no_relay_outlives_the_heavy_git_budget() -> R {
        let origin_port = silent_origin().await?;
        let (mut git, relay) = open_relay(&["origin.example"], origin_stub()).await?;
        request(&mut git, &by_name("origin.example"), origin_port).await?;
        assert_eq!(reply_status(&mut git).await?, SUCCEEDED);

        tokio::time::pause();
        let ended = tokio::time::timeout(HEAVY_OP_TIMEOUT + Duration::from_mins(1), relay).await;
        assert!(
            ended.is_ok(),
            "a relay neither side closes must end with the heavy git budget"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_lookup_that_never_answers_is_given_up() -> R {
        let asked = Arc::new(Notify::new());
        let (mut git, relay) = open_relay(&[], Unanswered(Arc::clone(&asked))).await?;
        request(&mut git, &by_name("slow.example"), 443).await?;
        asked.notified().await;

        tokio::time::pause();
        let ended = tokio::time::timeout(DIAL_TIMEOUT + Duration::from_mins(1), relay).await;
        assert!(
            ended.is_ok(),
            "the guard waited on a lookup past its dial budget"
        );
        assert_eq!(reply_status(&mut git).await?, HOST_UNREACHABLE);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn an_address_that_never_answers_falls_through_to_the_next() {
        let silent = SocketAddr::from(([192, 0, 2, 1], 443));
        let answering = SocketAddr::from(([198, 51, 100, 1], 443));
        let connect = |target| async move {
            if target == silent {
                return std::future::pending().await;
            }
            Ok(target)
        };

        let dialed = dial(&[silent, answering], Instant::now() + DIAL_TIMEOUT, connect).await;

        assert_eq!(
            dialed,
            Some(answering),
            "the guard spent the dial budget on an address that never answers"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_dial_no_address_answers_ends_within_the_dial_budget() {
        let targets: Vec<SocketAddr> = (1..=10)
            .map(|host| SocketAddr::from(([192, 0, 2, host], 443)))
            .collect();
        let never = |_| std::future::pending::<io::Result<()>>();

        let dialing = dial(&targets, Instant::now() + DIAL_TIMEOUT, never);
        let dialed = tokio::time::timeout(DIAL_TIMEOUT + Duration::from_secs(1), dialing).await;

        assert!(
            matches!(dialed, Ok(None)),
            "the guard dialed past its budget: {dialed:?}"
        );
    }

    #[tokio::test]
    async fn a_client_that_never_speaks_is_let_go() -> R {
        let (_git, relay) = open_relay(&[], Stub(Vec::new())).await?;

        tokio::time::pause();
        let ended = tokio::time::timeout(HANDSHAKE_TIMEOUT + Duration::from_mins(1), relay).await;
        assert!(
            ended.is_ok(),
            "a client that sends no SOCKS request held the guard"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_malformed_socks_request_is_never_relayed() -> R {
        let greeting = [SOCKS_VERSION, 1, NO_AUTHENTICATION];
        let after_greeting = |request: &[u8]| [greeting.as_slice(), request].concat();
        let cases = [
            ("SOCKS4 greeting", vec![4, 1, NO_AUTHENTICATION]),
            ("no method the guard speaks", vec![SOCKS_VERSION, 1, 2]),
            (
                "BIND instead of CONNECT",
                after_greeting(&[SOCKS_VERSION, 2, 0, ADDRESS_V4, 127, 0, 0, 1, 0, 80]),
            ),
            (
                "unknown address type",
                after_greeting(&connect_request(&[9], 80)),
            ),
            (
                "name that is not UTF-8",
                after_greeting(&connect_request(&[ADDRESS_NAME, 2, 0xff, 0xfe], 80)),
            ),
        ];

        let mut relayed = Vec::new();
        for (name, bytes) in cases {
            let (mut git, relay) = open_relay(&[], Stub(Vec::new())).await?;
            git.write_all(&bytes).await?;
            let refused = matches!(relay.await?, Err(e) if e.kind() == io::ErrorKind::InvalidData);
            if !refused {
                relayed.push(name);
            }
        }
        assert!(
            relayed.is_empty(),
            "must be refused as malformed: {relayed:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn an_ipv6_literal_to_an_internal_address_is_refused() -> R {
        let (port, reached) = http_origin(NOT_FOUND.to_owned()).await?;

        let mut granted = Vec::new();
        for literal in [Ipv6Addr::LOCALHOST, "::ffff:127.0.0.1".parse()?] {
            let (mut git, _relay) = open_relay(&[], Stub(Vec::new())).await?;
            let address = [[ADDRESS_V6].as_slice(), &literal.octets()].concat();
            request(&mut git, &address, port).await?;
            if reply_status(&mut git).await? != NOT_ALLOWED {
                granted.push(literal);
            }
        }
        assert!(granted.is_empty(), "must be refused: {granted:?}");
        assert_eq!(
            reached.load(Ordering::SeqCst),
            0,
            "the guard dialed an internal IPv6 literal"
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "reaches github.com, gitlab.com and bitbucket.org over the internet"]
    async fn public_vendors_stay_reachable_through_the_guard() -> R {
        let guard = EgressGuard::start(Vec::new()).await?;
        let runner = GitRunner::guarded_by(&guard);

        let mut refused = Vec::new();
        for url in [
            "https://github.com/git/git.git",
            "http://github.com/git/git.git",
            "https://gitlab.com/gitlab-org/gitlab-foss.git",
            "https://bitbucket.org/atlassian/aui.git",
        ] {
            if let Err(e) = runner.run(None, &["ls-remote", url, "HEAD"], None).await {
                refused.push(format!("{url}: {e}"));
            }
        }
        assert!(refused.is_empty(), "must stay reachable: {refused:#?}");
        Ok(())
    }
}
