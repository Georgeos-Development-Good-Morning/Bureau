//! The rule both of the person's own web doors (`calendar_http.rs`, `uptime_http.rs`) follow when
//! an address they were given answers with a redirect. The doors follow redirects by hand, ask
//! the names themselves and connect only to the addresses they were told are allowed; this says
//! which those are.
//!
//! The rule, in the words of the doors' SSRF protection:
//! - The address the person gave is judged once. If every address its host has is inside this
//!   network (`router.lan`, a Nextcloud at home) it is *at home*, and may redirect anywhere. Any
//!   other is *public* and may never lead to a host that has an internal address, whatever the
//!   host's name looks like.
//! - The person's own host, met again on a later hop, keeps the addresses it had: it is not asked
//!   again, so a name that changes its answer between two hops cannot lead the connection
//!   somewhere the first answer did not (DNS rebinding), and a home server with both a home and a
//!   public address can redirect to itself.
//! - At most `MAX_REDIRECTS` redirects are followed, and only for the statuses `moved`.
//!
//! What stays in each door: the schemes it accepts, whether https may go down to http, what is
//! done with the headers, and how a refusal is worded.

use std::net::IpAddr;

/// Redirects followed after the first request.
pub(crate) const MAX_REDIRECTS: usize = 5;

/// Whether a status is a redirect that is followed.
pub(crate) fn moved(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// Why a hop may not be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The host has no address we could find.
    Unresolved,
    /// The address given is public and this host has an address inside this network.
    Inside,
}

struct Given {
    host: String,
    addrs: Vec<IpAddr>,
    home: bool,
}

/// The hops of one request, from the address the person gave.
pub(crate) struct Trail {
    internal: fn(IpAddr) -> bool,
    given: Option<Given>,
}

impl Trail {
    pub(crate) fn new(internal: fn(IpAddr) -> bool) -> Self {
        Self {
            internal,
            given: None,
        }
    }

    /// The addresses of the person's own host, if `host` is it: no lookup is needed.
    pub(crate) fn kept(&self, host: &str) -> Option<Vec<IpAddr>> {
        self.given
            .as_ref()
            .filter(|g| g.host == host)
            .map(|g| g.addrs.clone())
    }

    /// Judges the addresses a lookup found for `host`, the next hop's. The first one is the
    /// person's own and is never refused for what it is (an empty answer is returned as it is:
    /// a door that can still reach a name by other means, a proxy, decides what to do).
    pub(crate) fn admit(&mut self, host: &str, found: Vec<IpAddr>) -> Result<Vec<IpAddr>, Refused> {
        match &self.given {
            None => {
                self.given = Some(Given {
                    host: host.to_owned(),
                    home: !found.is_empty() && found.iter().all(|ip| (self.internal)(*ip)),
                    addrs: found.clone(),
                });
                Ok(found)
            }
            Some(_) if found.is_empty() => Err(Refused::Unresolved),
            Some(g) if !g.home && found.iter().any(|ip| (self.internal)(*ip)) => {
                Err(Refused::Inside)
            }
            Some(_) => Ok(found),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    /// 10.x and 127.x are "inside" here, like the door's own `internal_ip` for them.
    fn inside(ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(v4) => v4.octets()[0] == 10 || v4.octets()[0] == 127,
            IpAddr::V6(_) => false,
        }
    }

    /// One hop of a table: the host reached, what a lookup would find (None: not asked for), and
    /// what the rule says.
    type Row = (
        &'static str,
        Option<&'static [&'static str]>,
        Result<Vec<&'static str>, Refused>,
    );

    fn walk(rows: &[Row]) {
        let mut trail = Trail::new(inside);
        for (n, (host, found, want)) in rows.iter().enumerate() {
            let want: Result<Vec<IpAddr>, Refused> =
                want.clone().map(|a| a.into_iter().map(ip).collect());
            let got = match trail.kept(host) {
                Some(kept) => {
                    assert!(found.is_none(), "hop {n}: {host} is not looked up again");
                    Ok(kept)
                }
                None => {
                    let found =
                        found.unwrap_or_else(|| panic!("hop {n}: {host} must be looked up"));
                    trail.admit(host, found.iter().copied().map(ip).collect())
                }
            };
            assert_eq!(got, want, "hop {n}: {host}");
        }
    }

    #[test]
    fn a_public_address_may_lead_to_public_hosts_only() {
        walk(&[
            ("a.test", Some(&["8.8.8.8"]), Ok(vec!["8.8.8.8"])),
            ("b.test", Some(&["1.1.1.1"]), Ok(vec!["1.1.1.1"])),
            ("c.test", Some(&["10.0.0.5"]), Err(Refused::Inside)),
            (
                "d.test",
                Some(&["8.8.4.4", "127.0.0.1"]),
                Err(Refused::Inside),
            ),
            ("e.test", Some(&[]), Err(Refused::Unresolved)),
            ("10.1.1.1", Some(&["10.1.1.1"]), Err(Refused::Inside)),
        ]);
    }

    #[test]
    fn an_address_at_home_may_lead_anywhere() {
        walk(&[
            ("router.lan", Some(&["10.0.0.1"]), Ok(vec!["10.0.0.1"])),
            ("nas.lan", Some(&["10.0.0.7"]), Ok(vec!["10.0.0.7"])),
            ("a.test", Some(&["8.8.8.8"]), Ok(vec!["8.8.8.8"])),
            ("e.test", Some(&[]), Err(Refused::Unresolved)),
        ]);
    }

    #[test]
    fn a_host_with_one_public_address_among_its_own_is_public() {
        walk(&[
            (
                "mixed.test",
                Some(&["10.0.0.1", "8.8.8.8"]),
                Ok(vec!["10.0.0.1", "8.8.8.8"]),
            ),
            ("nas.lan", Some(&["10.0.0.7"]), Err(Refused::Inside)),
        ]);
    }

    #[test]
    fn the_given_host_met_again_keeps_the_addresses_it_had() {
        // A public name that would now answer with an inside address is not asked again.
        walk(&[
            ("a.test", Some(&["8.8.8.8"]), Ok(vec!["8.8.8.8"])),
            ("b.test", Some(&["1.1.1.1"]), Ok(vec!["1.1.1.1"])),
            ("a.test", None, Ok(vec!["8.8.8.8"])),
        ]);
        // A home server with an inside and a public address may redirect to itself.
        walk(&[
            ("nas.lan", Some(&["10.0.0.7"]), Ok(vec!["10.0.0.7"])),
            ("nas.lan", None, Ok(vec!["10.0.0.7"])),
        ]);
    }

    #[test]
    fn only_the_given_host_is_kept_not_the_hosts_after_it() {
        // b.test answers inside on its second visit: it was not the person's, so it is asked again.
        let mut trail = Trail::new(inside);
        assert!(trail.admit("a.test", vec![ip("8.8.8.8")]).is_ok());
        assert!(trail.admit("b.test", vec![ip("1.1.1.1")]).is_ok());
        assert_eq!(trail.kept("b.test"), None);
        assert_eq!(
            trail.admit("b.test", vec![ip("10.0.0.9")]),
            Err(Refused::Inside)
        );
    }

    #[test]
    fn a_first_host_that_nothing_resolves_is_left_to_the_door() {
        let mut trail = Trail::new(inside);
        assert_eq!(trail.admit("proxy-only.test", vec![]), Ok(vec![]));
        assert_eq!(trail.kept("proxy-only.test"), Some(vec![]));
        // and is public: it cannot lead inside
        assert_eq!(
            trail.admit("x.lan", vec![ip("10.0.0.1")]),
            Err(Refused::Inside)
        );
    }

    #[test]
    fn the_statuses_that_redirect() {
        for s in [301, 302, 303, 307, 308] {
            assert!(moved(s), "{s}");
        }
        for s in [200, 204, 300, 304, 305, 306, 309, 400, 404, 500] {
            assert!(!moved(s), "{s}");
        }
        assert_eq!(MAX_REDIRECTS, 5);
    }
}
