# secret-scanner

Finds API keys, access tokens, private keys and passwords in free text, such as support tickets, chat messages, error logs, pasted config files and emails, before the text is posted to a chat channel, stored in a data table, attached to a ticket or sent to an AI model. It reports where each secret is and what kind it is, and can replace it in place. The full secret is never returned.

Neblex also has a built-in Redact step for personal data (emails, phone numbers, card numbers). Use this module for credentials.

## Input

One record or an array of records:

```json
{
  "text": "Deploy failed. Logs:\nDATABASE_URL=postgres://app:Wint3r!2026x@db.internal:5432/prod\ncurl -H 'Authorization: Bearer abcDEF123456ghiJKL789mnoPQR' https://api.example.com/v1",
  "_options": { "mode": "redact" }
}
```

| `_options` key | Meaning | Default |
|---|---|---|
| `field` or `fields` | The text field, or a list of fields, to scan | `text` |
| `mode` | `report` (leave the text as it is) or `redact` (replace each secret with `[REDACTED_<KIND>]`) | `report` |
| `types` | Only report these kinds (see below) | all |
| `high_entropy` | Also report long random-looking strings with no known format (more false alarms: ids and hashes look similar) | `false` |

## Kinds

| Kind | Finds |
|---|---|
| `aws_access_key_id` | AWS access key ids (`AKIA`, `ASIA` ...) |
| `github_token`, `gitlab_token` | GitHub personal, OAuth, app and fine-grained tokens; GitLab personal, deploy and runner tokens |
| `slack_token`, `slack_webhook`, `webhook_url` | Slack bot, user and app tokens; Slack, Microsoft Teams and Discord webhook URLs |
| `stripe_key`, `stripe_test_key`, `webhook_signing_secret` | Stripe live and test secret or restricted keys; webhook signing secrets (`whsec_`) |
| `google_api_key`, `google_oauth_client_secret` | Google API keys and OAuth client secrets |
| `openai_api_key`, `anthropic_api_key`, `huggingface_token` | AI provider keys |
| `npm_token`, `pypi_token`, `sendgrid_api_key`, `shopify_token`, `digitalocean_token` | Other common service tokens |
| `private_key` | PEM private key blocks (RSA, EC, OpenSSH, PGP, PKCS#8), header to footer. Public keys and certificates are not secrets. |
| `jwt` | JSON Web Tokens (the header must decode to JSON with `alg`) |
| `url_password` | The password in `scheme://user:password@host` URLs and connection strings |
| `bearer_token`, `basic_auth` | Credentials in `Authorization: Bearer` and `Basic` headers |
| `labelled_secret` | A value after a label such as `password`, `pwd`, `secret`, `api_key`, `token` or `client_secret` (`=` or `:`), when it looks like a secret rather than a word or a number |
| `high_entropy_string` | Long random-looking strings, only with `high_entropy` |

Placeholders and examples are skipped: `${API_KEY}`, `<your-api-key>`, `xxxxxxxx`, `****`, `os.environ['TOKEN']`, and AWS's documentation example key.

## Output

For the input above:

```json
{
  "text": "Deploy failed. Logs:\nDATABASE_URL=postgres://app:[REDACTED_URL_PASSWORD]@db.internal:5432/prod\ncurl -H 'Authorization: Bearer [REDACTED_BEARER_TOKEN]' https://api.example.com/v1",
  "has_secrets": true,
  "secret_count": 2,
  "secrets": [
    { "field": "text", "kind": "url_password", "confidence": "high", "start": 49, "end": 61, "preview": "Wint…6x" },
    { "field": "text", "kind": "bearer_token", "confidence": "high", "start": 115, "end": 142, "preview": "abcD…QR" }
  ],
  "ok": true
}
```

`start` and `end` count characters in the field. `preview` shows the first four and last two characters, so a person can tell which key leaked and rotate it without seeing the whole value. `confidence` is `high` for known formats, `medium` for JWTs and labelled values, and `low` for high-entropy strings.

## Use it in a Neblex flow

1. Download `secret-scanner.wasm` from the [latest release](https://github.com/neblexhq/neblex-wasm-modules/releases/latest).
2. In Neblex, open **Custom Integrations**, choose **Add Sandboxed Module** and upload the file. Name it `secret-scanner`.
3. Add a step that uses the module's **Run module** operation after the step that receives the text (a ticket, an email, a chat message) and before it is posted or stored. Set `mode` to `redact`, then branch on `has_secrets` to tell the sender or the security team to rotate the key.

## Limits

The module finds secrets by format and by label. A password written in prose ("my password is the dog's name") or a key from a service it doesn't know, with no label in front, isn't found unless `high_entropy` catches it. It doesn't check whether a key is real or still active. Treat it as one layer of protection, not a guarantee.

## Build and test

```sh
../build.sh secret-scanner
docker run --rm -v "$PWD":/src -w /src rust:1-slim cargo test --lib
```

`test/sample.json` is a ready input for trying the module in a flow or with `../test/call.py`. The test tokens in `src/lib.rs` are made up and are put together from pieces when the tests run, so code scanners don't mistake them for leaked keys.
