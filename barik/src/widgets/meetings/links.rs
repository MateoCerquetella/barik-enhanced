//! Swift `MeetingLinkDetector`: strict HTTPS meeting-link validation and
//! extraction of the first valid link from free text.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    GoogleMeet,
    Zoom,
    MicrosoftTeams,
}

impl Service {
    pub fn symbol(self) -> &'static str {
        match self {
            Service::GoogleMeet => "video.fill",
            Service::Zoom => "video.circle.fill",
            Service::MicrosoftTeams => "person.2.fill",
        }
    }

    pub fn tint(self) -> crate::theme::Color {
        use crate::theme::Color;
        match self {
            Service::GoogleMeet => Color::GREEN,
            Service::Zoom => Color::BLUE,
            Service::MicrosoftTeams => Color::PURPLE,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeetingLink {
    pub url: String,
    pub service: Service,
}

/// Structured URL first, then the location text, then the notes.
pub fn detect(structured_url: Option<&str>, location: Option<&str>, notes: Option<&str>) -> Option<MeetingLink> {
    structured_url
        .and_then(validated_link)
        .or_else(|| location.and_then(first_validated_link))
        .or_else(|| notes.and_then(first_validated_link))
}

/// The subset of `URLComponents` the validation reads.
#[derive(Debug, PartialEq)]
struct Components {
    scheme: String,
    has_user: bool,
    port: Option<u32>,
    host: String,
    path: String,
}

/// Parses an absolute `scheme://authority/path?query#fragment` URL.
fn parse(url: &str) -> Option<Components> {
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let (scheme, rest) = url.split_once(':')?;
    let mut sc = scheme.chars();
    if !sc.next()?.is_ascii_alphabetic() || !sc.all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) {
        return None;
    }
    let rest = rest.strip_prefix("//")?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    let path_end = tail.find(['?', '#']).unwrap_or(tail.len());

    let (has_user, host_port) = match authority.rsplit_once('@') {
        Some((_, hp)) => (true, hp),
        None => (false, authority),
    };
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) if !p.contains(']') => {
            let port = if p.is_empty() {
                None
            } else if p.chars().all(|c| c.is_ascii_digit()) && p.len() <= 5 {
                Some(p.parse().ok()?)
            } else {
                return None;
            };
            (h, port)
        }
        _ => (host_port, None),
    };
    Some(Components {
        scheme: scheme.to_owned(),
        has_user,
        port,
        host: percent_decode(host)?,
        path: percent_decode(&tail[..path_end]).unwrap_or_default(),
    })
}

/// `URLComponents` decodes host and path; malformed escapes make them nil.
fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub fn validated_link(url: &str) -> Option<MeetingLink> {
    let c = parse(url)?;
    if !c.scheme.eq_ignore_ascii_case("https") || c.has_user || !matches!(c.port, None | Some(443)) {
        return None;
    }
    let host = c.host.to_lowercase();
    if host.is_empty() {
        return None;
    }
    let path: Vec<String> = c.path.split('/').filter(|p| !p.is_empty()).map(str::to_lowercase).collect();
    let service = if host == "meet.google.com" && is_google_meet_path(&path) {
        Service::GoogleMeet
    } else if host_matches(&host, "zoom.us") && is_zoom_path(&path) {
        Service::Zoom
    } else if (host_matches(&host, "teams.microsoft.com") || host_matches(&host, "teams.live.com"))
        && is_teams_path(&path)
    {
        Service::MicrosoftTeams
    } else {
        return None;
    };
    Some(MeetingLink { url: url.to_owned(), service })
}

fn host_matches(host: &str, root: &str) -> bool {
    host == root || host.strip_suffix(root).is_some_and(|p| p.ends_with('.'))
}

fn is_google_meet_path(c: &[String]) -> bool {
    match c.first() {
        None => false,
        Some(f) if f == "lookup" => c.len() >= 2 && !c[1].is_empty(),
        Some(f) => !f.is_empty(),
    }
}

fn is_zoom_path(c: &[String]) -> bool {
    match c.first().map(String::as_str) {
        Some("j" | "my" | "s" | "w") => c.len() >= 2 && !c[1].is_empty(),
        Some("wc") => c.len() >= 3 && (c[1] == "join" || c[1] == "j"),
        _ => false,
    }
}

fn is_teams_path(c: &[String]) -> bool {
    match c.first().map(String::as_str) {
        Some("meet") => c.len() >= 2 && !c[1].is_empty(),
        Some("l") if c.len() >= 3 => c[1] == "meetup-join" || c[1] == "meet",
        _ => false,
    }
}

/// Stand-in for `NSDataDetector` links: only `https://` candidates can pass
/// validation, so those are the only ones extracted. Trailing sentence
/// punctuation and unbalanced closing brackets are trimmed like the detector.
fn candidates(text: &str) -> impl Iterator<Item = &str> {
    let lower = text.to_ascii_lowercase();
    let starts: Vec<usize> = lower.match_indices("https://").map(|(i, _)| i).collect();
    starts.into_iter().map(move |start| {
        let rest = &text[start..];
        let end = rest.find(|c: char| c.is_whitespace() || "<>\"`".contains(c)).unwrap_or(rest.len());
        trim_trailing(&rest[..end])
    })
}

fn trim_trailing(mut s: &str) -> &str {
    loop {
        let Some(last) = s.chars().last() else { return s };
        let unbalanced = |open: char| s.matches(open).count() < s.matches(last).count();
        let trim = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' => true,
            ')' => unbalanced('('),
            ']' => unbalanced('['),
            '}' => unbalanced('{'),
            _ => false,
        };
        if !trim {
            return s;
        }
        s = &s[..s.len() - last.len_utf8()];
    }
}

fn first_validated_link(text: &str) -> Option<MeetingLink> {
    if text.is_empty() {
        return None;
    }
    candidates(text).find_map(validated_link)
}

/// Swift `MeetingJoinCoordinator.join`: hands exactly the validated URL to the opener.
pub fn join(link: &MeetingLink, open: &mut dyn FnMut(&str) -> bool) -> bool {
    open(&link.url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(link: &MeetingLink) -> String {
        parse(&link.url).unwrap().host
    }

    #[test]
    fn structured_url_has_priority_over_location_and_notes() {
        let link = detect(
            Some("https://us02web.zoom.us/j/123456789"),
            Some("https://meet.google.com/abc-defg-hij"),
            Some("https://teams.microsoft.com/l/meetup-join/19%3ameeting"),
        )
        .unwrap();
        assert_eq!(link.service, Service::Zoom);
        assert_eq!(host(&link), "us02web.zoom.us");
    }

    #[test]
    fn invalid_structured_url_falls_back_to_location_before_notes() {
        let link = detect(
            Some("https://example.com/not-a-meeting"),
            Some("Room 3 — https://meet.google.com/abc-defg-hij"),
            Some("https://us02web.zoom.us/j/987654321"),
        )
        .unwrap();
        assert_eq!(link.service, Service::GoogleMeet);
        assert_eq!(host(&link), "meet.google.com");
    }

    #[test]
    fn supported_meeting_shapes_are_recognized() {
        let cases = [
            ("https://meet.google.com/abc-defg-hij", Service::GoogleMeet),
            ("https://meet.google.com/lookup/team-sync", Service::GoogleMeet),
            ("https://zoom.us/j/123456789", Service::Zoom),
            ("https://us02web.zoom.us/my/team-room", Service::Zoom),
            ("https://zoom.us/wc/join/123456789", Service::Zoom),
            ("https://teams.microsoft.com/l/meetup-join/19%3ameeting", Service::MicrosoftTeams),
            ("https://teams.live.com/meet/123456789", Service::MicrosoftTeams),
        ];
        for (url, service) in cases {
            assert_eq!(validated_link(url).map(|l| l.service), Some(service), "{url}");
        }
    }

    #[test]
    fn notes_detection_handles_surrounding_punctuation() {
        let link =
            detect(None, None, Some("Join here (https://teams.live.com/meet/123456789). See you soon.")).unwrap();
        assert_eq!(link.service, Service::MicrosoftTeams);
        assert_eq!(host(&link), "teams.live.com");
        assert_eq!(link.url, "https://teams.live.com/meet/123456789");
    }

    #[test]
    fn host_and_scheme_lookalikes_are_rejected() {
        let rejected = [
            "http://meet.google.com/abc-defg-hij",
            "ftp://zoom.us/j/123456789",
            "https://meet.google.com.evil.example/abc-defg-hij",
            "https://evil.example/meet.google.com/abc-defg-hij",
            "https://fakezoom.us/j/123456789",
            "https://zoom.us.evil.example/j/123456789",
            "https://meet.google.com@evil.example/abc-defg-hij",
            "https://teams.microsoft.com.evil.example/l/meetup-join/id",
            "https://example.com/j/123456789",
        ];
        for url in rejected {
            assert_eq!(validated_link(url), None, "{url}");
        }
    }

    #[test]
    fn non_meeting_service_pages_are_rejected() {
        for url in [
            "https://meet.google.com/",
            "https://zoom.us/",
            "https://zoom.us/pricing",
            "https://teams.microsoft.com/",
            "https://teams.live.com/settings",
        ] {
            assert_eq!(validated_link(url), None, "{url}");
        }
    }

    #[test]
    fn uppercase_scheme_and_host_are_normalized() {
        assert_eq!(
            validated_link("HTTPS://MEET.GOOGLE.COM/abc-defg-hij").map(|l| l.service),
            Some(Service::GoogleMeet)
        );
    }

    #[test]
    fn ports_other_than_443_and_bad_escapes_are_rejected() {
        assert_eq!(validated_link("https://zoom.us:443/j/1").map(|l| l.service), Some(Service::Zoom));
        assert_eq!(validated_link("https://zoom.us:8443/j/1"), None);
        assert_eq!(validated_link("https://zoom.us:abc/j/1"), None);
        assert_eq!(validated_link("https://zoom%2Eus%zz/j/1"), None);
        assert_eq!(validated_link("https:///j/1"), None);
    }

    #[test]
    fn first_valid_link_in_text_wins() {
        let link = detect(None, Some("https://example.com/x, then https://zoom.us/j/42!"), None).unwrap();
        assert_eq!(link.url, "https://zoom.us/j/42");
    }

    #[test]
    fn join_delegates_exactly_one_validated_url() {
        let link = validated_link("https://us02web.zoom.us/j/123456789").unwrap();
        let mut opened = Vec::new();
        assert!(join(&link, &mut |u| {
            opened.push(u.to_owned());
            true
        }));
        assert_eq!(opened, ["https://us02web.zoom.us/j/123456789"]);
    }
}
