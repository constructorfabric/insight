use reqwest::header::{COOKIE, LOCATION, SET_COOKIE};

use super::kc;

const MAX_HOPS: usize = 20;

#[derive(Default)]
struct CookieJar {
    cookies: Vec<(String, String, String)>,
}

impl CookieJar {
    fn store(&mut self, resp: &reqwest::Response) {
        for raw in resp
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|h| h.to_str().ok())
        {
            let mut parts = raw.split(';').map(str::trim);
            let Some((name, value)) = parts.next().and_then(|pair| pair.split_once('=')) else {
                continue;
            };
            let path = parts
                .find_map(|attr| attr.strip_prefix("Path="))
                .unwrap_or("/");
            self.cookies.retain(|(n, p, _)| !(n == name && p == path));
            if !value.is_empty() {
                self.cookies
                    .push((name.to_owned(), path.to_owned(), value.to_owned()));
            }
        }
    }

    fn header_for(&self, url: &reqwest::Url) -> String {
        self.cookies
            .iter()
            .filter(|(_, path, _)| url.path().starts_with(path.as_str()))
            .map(|(name, _, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

pub async fn authorize(authorize_url: &str, idp_alias: &str, user: &str) -> String {
    let http = kc::http();
    let mut jar = CookieJar::default();
    let mut url = reqwest::Url::parse(&format!("{authorize_url}&kc_idp_hint={idp_alias}")).unwrap();
    let mut credentials = None;

    for _ in 0..MAX_HOPS {
        let request = match credentials.take() {
            Some(form) => http.post(url.clone()).form(&form),
            None => http.get(url.clone()),
        };
        let resp = request
            .header(COOKIE, jar.header_for(&url))
            .send()
            .await
            .unwrap();
        jar.store(&resp);

        if resp.status().is_redirection() {
            let next = url
                .join(resp.headers()[LOCATION].to_str().unwrap())
                .unwrap();
            if !next.as_str().starts_with(&kc::base()) {
                return next.into();
            }
            url = next;
            continue;
        }

        let status = resp.status();
        let page = resp.text().await.unwrap();
        assert!(
            status == 200 && page.contains("id=\"kc-form-login\""),
            "a brokered login through {idp_alias} must reach only login forms, got {status} at {url}: {}",
            page.chars().take(500).collect::<String>()
        );
        url = reqwest::Url::parse(&kc::login_form_action(&page)).unwrap();
        credentials = Some([
            ("username", user.to_owned()),
            ("password", kc::user_password()),
            ("credentialId", String::new()),
        ]);
    }
    panic!("a brokered login through {idp_alias} did not leave Keycloak in {MAX_HOPS} hops");
}
