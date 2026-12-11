# Acceptable use and monitoring etiquette

Lookout fetches other people's web pages on a schedule. Used well, it lets
you find out within minutes that your own site was defaced. Used carelessly,
it is an unwanted crawler. This page explains what is expected of you.
It is guidance, not legal advice. If you are unsure, ask the site owner.

## Get permission

**Watch sites you own, operate, or have permission to monitor.** That
includes your organisation's sites, a client's site under a contract that
covers monitoring, and your suppliers' pages when they agree.

For any other site, a low-frequency check of a public page (for example a
competitor's pricing page once a day) is usually fine. It is like a person
visiting. Still read the site's terms first (see below), and stop if the
owner asks.

Do not use Lookout to:

- probe hosts or networks you are not authorised to test, or to get around
  the SSRF guard to reach internal systems you have no right to see
- watch pages behind a login you are not entitled to use, or share
  credentials to do so
- collect personal data at scale, track individuals, or stalk anyone
- generate load against a site, or try to degrade it

## Keep intervals sensible

Every check is a real request to someone's server. The minimum interval is
60 seconds, but that is a floor, not a recommendation.

| Page | Suggested interval |
| --- | --- |
| Your own homepage or login page, for defacement detection | 5 to 15 minutes |
| Other important pages on your own site | 15 to 60 minutes |
| Pages you do not own | Hourly or daily |
| Large or slow pages | As long as you can accept |

Other points:

- Fewer, well-chosen pages are better than crawling a site. Lookout watches
  pages, not whole sites.
- Lookout limits how many checks run against one host at a time
  (`LOOKOUT_PER_HOST_CONCURRENCY`, default 2). Keep it low for sites you do not
  own. A minimum gap between requests to one host is planned (#91).
- A watch that keeps failing is still sending requests. Fix it, raise its
  interval or disable it. The watch list shows consecutive failures.

## robots.txt

`robots.txt` tells automated clients which paths a site wants left alone.
Lookout does not read it yet. Support is planned (#91) and will be on by
default, with a per-watch override for sites you own. Until then, check it
yourself:

- For sites you own, you decide. Monitoring your own pages is a legitimate
  use, even where `robots.txt` asks crawlers to stay away.
- For other sites, do not watch paths that `robots.txt` disallows for all
  user agents (`User-agent: *`), unless the owner has agreed.

## Terms of use

Many sites' terms forbid automated access, or allow it only within limits.
Read the terms of any site you do not own before watching it. If they forbid
automated access, do not watch it without permission. Lookout's MIT licence
gives you rights to the software, not to anyone else's site.

## Identify yourself

Lookout's default user agent names the software and links to this project:

```text
Lookout/<version> (+https://github.com/jusso-dev/lookout)
```

You can change it with `LOOKOUT_USER_AGENT`. Keep it honest and contactable:
add your organisation and a contact URL or email, for example
`Lookout/0.2 (+https://example.com/monitoring; ops@example.com)`. Never set it
to impersonate a browser or a search engine crawler to get around blocking.
If a site blocks Lookout, respect that.

## Personal data

Snapshots store the text of watched pages, which may include names, contact
details or other personal data. You are responsible for that data under the
privacy law that applies to you (in Australia, for example, the Privacy Act
1988). Watch only what you need, use include and exclude selectors to keep
personal data out of snapshots, and limit who can access your instance.

If you turn on AI analysis (Epic 5), diffs go to the provider you configure.
Read the AI data handling page before enabling it.

## If you are on the receiving end

If an instance of Lookout is fetching your site and you want it to stop,
contact the operator through the details in its user agent. This project
cannot see or control other people's instances. If the user agent has been
changed to hide the operator, block it as you would any unwanted crawler.
