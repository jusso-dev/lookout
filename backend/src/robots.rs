//! robots.txt matching (RFC 9309).
//!
//! The group for Lookout's product token is used if present, else the `*`
//! group. Within a group the longest matching `Allow` or `Disallow` path
//! wins, `Allow` on a tie. Paths support `*` (any run of characters) and a
//! trailing `$` (end of URL). Unknown lines are ignored.

/// Longest robots.txt body that is parsed; the rest is ignored (RFC 9309
/// requires at least 500 KiB).
pub const MAX_BYTES: usize = 512 * 1024;

/// The product token robots.txt groups are matched against: the user agent
/// up to the first `/` or space, lowercased (`Lookout/0.2 (+...)` gives
/// `lookout`).
pub fn product_token(user_agent: &str) -> String {
    user_agent
        .split(['/', ' '])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Whether `agent` (a product token) may fetch `path` (path and query).
pub fn allows(robots_txt: &str, agent: &str, path: &str) -> bool {
    let rules = rules_for(robots_txt, agent);
    let best = rules
        .iter()
        .filter(|(_, pattern)| matches(pattern, path))
        .max_by_key(|(allow, pattern)| (pattern.len(), *allow));
    best.is_none_or(|(allow, _)| *allow)
}

/// `(allow, pattern)` pairs of the group that applies to `agent`.
fn rules_for(text: &str, agent: &str) -> Vec<(bool, String)> {
    let text = &text[..floor_char_boundary(text, MAX_BYTES)];
    let mut specific: Option<Vec<(bool, String)>> = None;
    let mut wildcard: Option<Vec<(bool, String)>> = None;
    // Agents named by the group being read, and whether its rules started
    // (a user-agent line after a rule starts a new group).
    let mut agents: Vec<String> = Vec::new();
    let mut in_rules = false;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        match key.as_str() {
            "user-agent" => {
                if in_rules {
                    agents.clear();
                    in_rules = false;
                }
                agents.push(value.to_ascii_lowercase());
            }
            "allow" | "disallow" => {
                in_rules = true;
                // An empty Disallow allows everything: no rule.
                if value.is_empty() {
                    for group in groups(&agents, agent, &mut specific, &mut wildcard) {
                        group.get_or_insert_default();
                    }
                    continue;
                }
                let rule = (key == "allow", value.to_owned());
                for group in groups(&agents, agent, &mut specific, &mut wildcard) {
                    group.get_or_insert_default().push(rule.clone());
                }
            }
            _ => {}
        }
    }
    specific.or(wildcard).unwrap_or_default()
}

/// The groups (specific and/or wildcard) the current agent lines select.
fn groups<'a>(
    agents: &[String],
    agent: &str,
    specific: &'a mut Option<Vec<(bool, String)>>,
    wildcard: &'a mut Option<Vec<(bool, String)>>,
) -> Vec<&'a mut Option<Vec<(bool, String)>>> {
    let mut out = Vec::new();
    if agents.iter().any(|a| a == agent) {
        out.push(specific);
    }
    if agents.iter().any(|a| a == "*") {
        out.push(wildcard);
    }
    out
}

/// Match a robots.txt path pattern against the start of `path`.
fn matches(pattern: &str, path: &str) -> bool {
    let (pattern, anchored) = match pattern.strip_suffix('$') {
        Some(p) => (p, true),
        None => (pattern, false),
    };
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = path.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    for (i, part) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        if last && anchored {
            return rest.ends_with(part);
        }
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    !anchored || rest.is_empty()
}

fn floor_char_boundary(s: &str, max: usize) -> usize {
    if s.len() <= max {
        return s.len();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROBOTS: &str = "\
# comment
User-agent: *
Disallow: /private
Allow: /private/public
Disallow: /*.pdf$

User-agent: Lookout
User-agent: other
Disallow: /no-lookout
Allow: /
";

    #[test]
    fn product_token_from_user_agent() {
        assert_eq!(
            product_token("Lookout/0.2.0 (+https://github.com/jusso-dev/lookout)"),
            "lookout"
        );
        assert_eq!(product_token("Custom Bot"), "custom");
    }

    #[test]
    fn specific_group_wins_over_wildcard() {
        assert!(!allows(ROBOTS, "lookout", "/no-lookout/page"));
        assert!(allows(ROBOTS, "lookout", "/private"));
        assert!(!allows(ROBOTS, "somebot", "/private/x"));
        assert!(allows(ROBOTS, "somebot", "/no-lookout"));
    }

    #[test]
    fn longest_match_and_allow_on_tie() {
        assert!(allows(ROBOTS, "somebot", "/private/public/page"));
        assert!(!allows(ROBOTS, "somebot", "/privatex"));
        assert!(allows("User-agent: *\nDisallow: /a\nAllow: /a", "x", "/a"));
    }

    #[test]
    fn wildcards_and_anchors() {
        assert!(!allows(ROBOTS, "somebot", "/docs/file.pdf"));
        assert!(allows(ROBOTS, "somebot", "/docs/file.pdf?x=1"));
        assert!(matches("/a*c", "/abc/d"));
        assert!(matches("/a*c$", "/abbc"));
        assert!(!matches("/a*c$", "/abcd"));
        assert!(matches("/$", "/"));
        assert!(!matches("/$", "/x"));
    }

    #[test]
    fn empty_or_missing_rules_allow() {
        assert!(allows("", "lookout", "/"));
        assert!(allows("User-agent: *\nDisallow:", "lookout", "/x"));
        assert!(allows("garbage\n\u{0}\nnot: a rule", "lookout", "/x"));
        assert!(!allows("User-agent: *\nDisallow: /", "lookout", "/x"));
    }

    #[test]
    fn huge_files_are_cut_at_a_char_boundary() {
        let big = format!("User-agent: *\nDisallow: /x\n{}", "é".repeat(MAX_BYTES));
        assert!(!allows(&big, "lookout", "/x"));
    }
}
