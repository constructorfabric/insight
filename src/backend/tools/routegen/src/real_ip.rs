use std::net::IpAddr;

pub fn parse_set_real_ip_from(value: &str) -> Result<String, String> {
    if let Some((addr, prefix)) = value.split_once('/') {
        if prefix.is_empty() || !prefix.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid(value));
        }
        let ip: IpAddr = addr.parse().map_err(|_| invalid(value))?;
        let bits: u16 = prefix.parse().map_err(|_| invalid(value))?;
        let max = match ip {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => 128,
        };
        if bits > max {
            return Err(invalid(value));
        }
        return Ok(value.to_owned());
    }

    value
        .parse::<IpAddr>()
        .map(|_| value.to_owned())
        .map_err(|_| invalid(value))
}

fn invalid(value: &str) -> String {
    format!("invalid value {value:?}: expected an IP address or CIDR")
}

#[cfg(test)]
mod tests {
    use super::parse_set_real_ip_from;

    #[test]
    fn accepts_ipv4_and_ipv6_addresses_and_cidrs() {
        for value in [
            "10.0.0.1",
            "10.0.0.0/8",
            "192.168.0.0/16",
            "0.0.0.0/0",
            "255.255.255.255/32",
            "::1",
            "2001:db8::1",
            "2001:db8::/32",
            "::/0",
            "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff/128",
        ] {
            assert_eq!(
                parse_set_real_ip_from(value).as_deref(),
                Ok(value),
                "should accept: {value}"
            );
        }
    }

    #[test]
    fn rejects_tokens_that_are_not_an_ip_or_cidr() {
        for value in [
            "*",
            "10.0.0.0/8;",
            "10.0.0.1; include /tmp/x",
            "ingress.example",
            "localhost",
            "10.0.0.0/33",
            "2001:db8::/129",
            "10.0.0.0/",
            "/8",
            "10.0.0.0/8/1",
            "10.0.0.0/+8",
            "unix:",
            "",
        ] {
            assert!(
                parse_set_real_ip_from(value).is_err(),
                "should reject: {value:?}"
            );
        }
    }
}
