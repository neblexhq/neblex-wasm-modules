# phone-number

Reads a phone number in any common format and tells you what it is: whether it is valid under its country's numbering plan, which country it belongs to, its type (mobile, landline, toll-free, premium rate, VoIP...), its extension, and the number in E.164, international, national and `tel:` formats. The rules come from Google's libphonenumber metadata (through the [phonenumber](https://crates.io/crates/phonenumber) crate).

Neblex's built-in **Normalize** step already turns phone numbers into E.164. Use this module when you also need the number type (for example, to send SMS only to mobiles), the country of a number, or the extension, which Normalize drops.

## Input

One record or an array of records, each with a phone number:

```json
{ "contact": "Dana Reyes", "phone": "(415) 555-2671 x305", "_options": { "region": "US" } }
```

| `_options` key | Meaning | Default |
|---|---|---|
| `field` | Which field holds the phone number | `phone` |
| `into` | Name of the field to add | `phone_info` |
| `region` | Two-letter country code for numbers written without `+` or an international prefix (`US`, `GB`, `DE`...) | none |
| `country_field` | A field with each record's country, as a code (`DE`, `DEU`) or a name (`Germany`, `Deutschland`); it wins over `region` | none |
| `address_fields` | Fields with each record's address (`["street", "city"]`). The country is read from a country name, a US state or Canadian province, or a ZIP or Canadian postal code, and is used when `country_field` gives none | none |
| `list` | A field holding many records (or numbers) to check in one call; see [Many numbers in one call](#many-numbers-in-one-call) | none |

A number that starts with `+` or an international prefix (`00`, `011`) keeps its own country whatever the options say. Letters are read as keypad digits (`1-800-FLOWERS`).

### Country and area code from the address

With `country_field` or `address_fields`, each record gets its own country, so one list can mix countries:

```json
{ "phone": "555-0142 x12", "address": "Anchorage, AK 99501", "_options": { "address_fields": ["address"] } }
```

A US or Canadian number written with only 7 digits has no area code. When the address names a state or province with a single area code, it is filled in and reported in `area_code_inferred`:

```json
{ "phone_info": { "valid": true, "e164": "+19075550142", "region": "US", "extension": "12", "area_code_inferred": "907", "region_source": "address" } }
```

When the state or province has several area codes, the module never picks one. The number stays invalid and the possible codes are listed, for a person or a later step to choose (Halifax, Nova Scotia, here):

```json
{ "phone_info": { "valid": false, "reason": "missing area code: NS has 2 area codes", "area_code_candidates": ["782", "902"], "region": "CA", "region_source": "address" } }
```

The list of area codes per state and province comes from Google's libphonenumber location data (Apache-2.0). `tools/gen_area_codes.py` regenerates it.

## Output

The record comes back with `phone_info` added:

```json
{
  "phone_info": {
    "valid": true,
    "e164": "+14155552671",
    "international": "+1 415-555-2671 ext. 305",
    "national": "(415) 555-2671 ext. 305",
    "rfc3966": "tel:+1-415-555-2671;ext=305",
    "country_code": 1,
    "region": "US",
    "type": "fixed_line_or_mobile",
    "extension": "305"
  },
  "ok": true
}
```

| Field | Values |
|---|---|
| `valid` | `true` when the number fits the country's numbering plan (length and number ranges) |
| `reason` | Why it is not valid: `empty`, `no country: add a + and country code, or set _options.region`, `not a valid number under the country's numbering plan`, or a parsing error |
| `region` | The country the number belongs to. Countries that share a code are told apart (`+1 416...` is `CA`, `+44 7911...` is `GG`, Guernsey) |
| `type` | `mobile`, `fixed_line`, `fixed_line_or_mobile`, `toll_free`, `premium_rate`, `shared_cost`, `voip`, `personal`, `pager`, `uan`, `voicemail` or `unknown` |
| `extension` | The extension (`x305`, `ext 12`), or `null` |
| `region_source` | Where the country came from: `number` (it starts with `+` or an international prefix), `country_field`, `address`, `default` (the `region` option), or `null` |
| `area_code_inferred`, `area_code_candidates` | For 7-digit US and Canadian numbers: the area code filled in from the address, or the possible ones when there are several |

The original field is left as it was. An invalid number still gets `ok: true`, with `valid: false` and a `reason`, so you can route it to a review queue.

## Limits

- **US and Canadian numbers are `fixed_line_or_mobile`.** Mobiles and landlines share number ranges there, so the type can't be read from the number. Finding that out needs a carrier lookup service.
- Valid means the number could exist under the numbering plan, not that it is in service.
- Each call loads the numbering data first, which takes far longer than checking a number. In Neblex the module runs once per record, so for large lists use [one call for many numbers](#many-numbers-in-one-call).
- Addresses are read for countries, US states, Canadian provinces and postal codes, not for cities. A 7-digit number is only completed from a state or province with one area code.

## Many numbers in one call

Put the records in a list field and name it in `list`, for example after a Batch or Aggregate step:

```json
{
  "contacts": [
    { "id": 1, "phone": "(415) 555-2671", "country": "US" },
    { "id": 2, "phone": "07400 123456", "country": "United Kingdom" },
    "+49 30 1234567"
  ],
  "_options": { "list": "contacts", "country_field": "country" }
}
```

Each record in the list gets its own `phone_info`; plain strings in the list are replaced by their result. A `phone` field that holds a list of numbers also works, and `phone_info` is then a list in the same order. In our test, 1,000 numbers took about 0.16 s in one call, against about 0.1 s for each number checked in a call of its own.

## Use it in a Neblex flow

1. Download `phone-number.wasm` from the [latest release](https://github.com/neblexhq/neblex-wasm-modules/releases/latest).
2. In Neblex, open **Custom Integrations**, choose **Add Sandboxed Module** and upload the file. Name it `phone-number`.
3. Add a step that uses the module's **Run module** operation after a CRM, form or file step that returns contacts. Map the number to `phone` and set `_options.region` to the country most of your numbers are from, or `country_field` / `address_fields` when contacts are in several countries.

## Build and test

```sh
../build.sh phone-number
docker run --rm -v "$PWD":/src -w /src rust:1-slim cargo test --lib
```

`test/sample.json` has a US number with an extension, a UK mobile, a German landline and an invalid number.
