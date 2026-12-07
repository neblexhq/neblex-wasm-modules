# url-inspector

Pulls every link out of an email, a ticket, a chat message or a web page and flags the ones built to mislead: lookalike domains written with letters from another alphabet, link text that shows one site while the link goes to another, `paypal.com@203.0.113.9` tricks, IP addresses written as numbers, well-known domains used as subdomains, link shorteners, `javascript:` links and redirects. Use it to triage reported phishing, to hold suspicious inbound email for a person, or to check links before an AI step or an agent follows them.

It reads links from plain text (including defanged indicators such as `hxxps://evil[.]example`) and from HTML (`<a href>` with its text, form actions, iframe and script sources). It doesn't visit any link.

## Input

One record or an array of records:

```json
{
  "subject": "Action required: your account is locked",
  "body": "<p>We noticed unusual sign-ins. <a href=\"https://secure-login.example-verify.top/signin\">https://www.paypal.com/signin</a></p> ...",
  "_options": { "field": "body" }
}
```

| `_options` key | Meaning | Default |
|---|---|---|
| `field` or `fields` | The field, or a list of fields, with text, HTML or a single URL | `text` |
| `format` | `text`, `html` or `auto` (treated as HTML when it has links or common tags) | `auto` |
| `trusted_domains` | Your own domains and those of tools you send email with; links to them and their subdomains are marked `trusted` and never reported as link text mismatches | none |

## Output

For `test/sample.json` (shortened):

```json
{
  "risk": "high",
  "url_count": 4,
  "urls": [
    {
      "url": "https://secure-login.example-verify.top/signin",
      "link_text": "https://www.paypal.com/signin",
      "host": "secure-login.example-verify.top",
      "domain": "example-verify.top",
      "risk": "high",
      "findings": [
        { "kind": "risky_tld", "severity": "low", "detail": ".top is a top-level domain often used for throwaway sites" },
        { "kind": "link_text_mismatch", "severity": "high", "detail": "the text shows paypal.com but the link goes to example-verify.top" }
      ],
      "defanged": "hxxps://secure-login[.]example-verify[.]top/signin"
    },
    {
      "url": "https://xn--80ak6aa92e.com/id",
      "link_text": "our ID page",
      "host": "аррӏе.com",
      "risk": "high",
      "findings": [ { "kind": "lookalike_domain", "severity": "high", "detail": "аррӏе.com uses letters from another alphabet and reads as apple.com" } ]
    },
    { "url": "https://bit.ly/3xYz", "risk": "low", "findings": [ { "kind": "shortener", "severity": "low", "detail": "a link shortener hides where the link goes" } ] },
    { "url": "https://www.paypal.com/help", "link_text": "Help Center", "risk": "none", "findings": [] }
  ],
  "ok": true
}
```

Each URL also has `scheme`, `field` and, where they apply, `port`, `trusted` and `redirect_to`. `domain` is the registered domain (`example.co.uk` for `www.example.co.uk`); it is worked out from a short list of country second-level domains, not the full public suffix list. `defanged` is safe to paste into a ticket or chat without becoming a clickable link. `risk` is the highest severity on the record.

## Checks

| Kind | Severity | Found |
|---|---|---|
| `lookalike_domain` | high | A domain (punycode or Unicode) that mixes Latin with Cyrillic or Greek letters, or is spelled entirely in lookalikes, with the domain it imitates |
| `link_text_mismatch` | high | HTML link text that shows a domain different from where the link goes |
| `userinfo_trick` | high | A domain before `@` in the address, so the link seems to go there but doesn't |
| `obfuscated_ip_host` | high | An IP address written as one number, in hex or in octal |
| `dangerous_scheme` | high (low for `data:` images) | `javascript:`, `vbscript:` and `data:` links |
| `ip_host`, `domain_in_subdomain`, `encoded_host`, `credentials_in_url`, `file_link` | medium | A plain IP address; a well-known name used as a subdomain (`paypal.com.account-check.example.net`); a percent-encoded host; a user name or password in the link; `file://` links to network shares |
| `international_domain`, `shortener`, `redirect`, `risky_tld`, `unusual_port`, `many_subdomains`, `unusual_scheme`, `very_long` | low | Context for a person: a real international domain, a link shortener, a redirect to another site in the query string (with the target in `redirect_to`), an often-abused top-level domain, and so on |

## Use it in a Neblex flow

1. Download `url-inspector.wasm` from the [latest release](https://github.com/neblexhq/neblex-wasm-modules/releases/latest).
2. In Neblex, open **Custom Integrations**, choose **Add Sandboxed Module** and upload the file. Name it `url-inspector`.
3. Add a step that uses the module's **Run module** operation after an email trigger, with the HTML body in `body` and your domains in `trusted_domains`, then branch on `risk`: hold `high` for a person, and log or tag the rest.

## Limits

The module judges links by how they are written. It doesn't visit them, follow redirects or shorteners, or check reputation or blocklists, so a phishing site on an ordinary-looking new domain isn't flagged. Tracking links from email tools put a different domain behind visible text; add those domains to `trusted_domains`.

## Build and test

```sh
../build.sh url-inspector
docker run --rm -v "$PWD":/src -w /src rust:1-slim cargo test --lib
```

`test/sample.json` is a ready input for trying the module in a flow or with `../test/call.py`.
