# file-type-checker

Checks what a file really is from its bytes, not its name, and flags content that can run code or hide other files: programs disguised as documents, double extensions, Office macros, documents that load a template from the internet, PDF JavaScript and launch actions, scripts in SVG and HTML files, and archives that contain programs, other archives or far more data than they appear to. Use it on email attachments, form uploads and files picked up from SFTP before a flow stores, forwards or opens them.

It checks structure, not signatures. It doesn't recognise known malware and isn't a replacement for antivirus scanning. Neblex's Read Document step also reports active content in the documents it reads.

## Input

A file object, as Neblex file steps and triggers pass it, or a base64 string (a `data:` URL works too):

```json
{
  "message_id": "<8812@mail.example.com>",
  "file": { "name": "Q4 report.docx", "content_type": "application/vnd.openxmlformats-officedocument.wordprocessingml.document", "content": "UEsDBBQAAAAIA..." }
}
```

| `_options` key | Meaning | Default |
|---|---|---|
| `field` | The field with the file object or base64 string. With a plain string, the name is read from `name` or `filename` in the record. | `file` |
| `allowed_types` | Only these detected types pass, for example `["pdf", "png", "jpeg", "docx", "xlsx"]`; anything else is blocked | any |
| `max_size_mb` | Block files over this size | none |

## Output

For `test/sample.json`, a Word document with a macro project inside:

```json
{
  "message_id": "<8812@mail.example.com>",
  "file": { "name": "Q4 report.docx", "content_type": "application/vnd.openxmlformats-officedocument.wordprocessingml.document" },
  "size": 583,
  "detected": { "type": "docx", "mime": "application/vnd.openxmlformats-officedocument.wordprocessingml.document", "description": "a Word document" },
  "claimed": { "name": "Q4 report.docx", "extension": "docx", "content_type": "application/vnd.openxmlformats-officedocument.wordprocessingml.document" },
  "verdict": "block",
  "findings": [
    { "kind": "macros", "severity": "high", "detail": "contains macros: word/vbaProject.bin" }
  ],
  "ok": true
}
```

The file content is dropped from the output so the base64 isn't passed on twice; the other fields of the record are kept. `verdict` is `block` when any finding is high, `review` when any is medium, and otherwise `allow`.

## Checks

| Kind | Severity | Found |
|---|---|---|
| `executable` | high | Windows, Linux and macOS programs, shortcuts (.lnk), compiled help (.chm), installers (.msi), HTML applications (.hta) and scripts |
| `type_mismatch` | high for a disguised program, otherwise medium | The content doesn't match the file extension (a PDF that is really a ZIP, a .jpg that is a program) |
| `content_type_mismatch` | high for a program, otherwise low | The content doesn't match the declared MIME type |
| `double_extension`, `bidi_in_name`, `padded_name` | high, high, medium | `invoice.pdf.exe`, a right-to-left character that reverses the extension, runs of spaces that push the extension out of view |
| `macros` | high | VBA projects in Word, Excel and PowerPoint files (new and 97-2003 formats), Excel 4.0 macro sheets, OpenDocument Basic macros |
| `external_template` | high | Office files that load a template, frame or object from a URL when opened |
| `embedded_objects` | medium (high for OLE packages in RTF) | Embedded OLE objects and ActiveX controls |
| `pdf_javascript`, `pdf_launch` | high | JavaScript and launch actions, including names hidden with `#xx` escapes or inside compressed object streams |
| `pdf_auto_action`, `pdf_embedded_file`, `pdf_active_content`, `pdf_external_action` | medium | Actions on open, attached files, rich media or XFA forms, form submits and links to other files |
| `pdf_offset_header` | medium | A PDF header that isn't at the start of the file, a way to make one file valid as two types |
| `script`, `html_smuggling` | medium for HTML, high for SVG; high | Scripts and event handlers; pages that build a file from embedded data and download it |
| `password_form`, `xml_external_entity`, `auto_redirect` | medium, high, low | Saved login pages, XML external entities (XXE), meta refresh |
| `executable_in_archive`, `nested_archive`, `path_traversal` | high, medium, medium | ZIP entries that are programs or scripts (by name or by content), archives or disk images inside, paths such as `../` |
| `archive_bomb` | high or medium | A ZIP that unpacks to over 1 GB, or over 100 times its size when large |
| `encrypted_archive`, `encrypted_document`, `pdf_encrypted` | medium, medium, low | Contents that can't be checked because they are password-protected or encrypted |
| `archive_not_inspected` | low | 7-Zip, RAR, gzip, tar and other archives, whose contents this module doesn't open |
| `type_not_allowed`, `too_large`, `empty_file` | high, high, medium | From `allowed_types` and `max_size_mb`; a file with no content |

Detected types include PDF, Office (docx, xlsx, pptx, vsdx and the 97-2003 formats, Outlook msg), OpenDocument, RTF, images (PNG, JPEG, GIF, WebP, TIFF, BMP, HEIC), audio and video, ZIP, JAR, APK, EPUB, 7-Zip, RAR, gzip, bzip2, xz, tar, CAB, ISO and VHD disk images, OneNote, programs and scripts, HTML, SVG, XML, JSON, CSV, iCalendar, vCard, EDI, email (.eml), SQLite, Parquet and WebAssembly.

## Use it in a Neblex flow

1. Download `file-type-checker.wasm` from the [latest release](https://github.com/neblexhq/neblex-wasm-modules/releases/latest).
2. In Neblex, open **Custom Integrations**, choose **Add Sandboxed Module** and upload the file. Name it `file-type-checker`.
3. Add a step that uses the module's **Run module** operation after an email trigger, a form upload or an SFTP download, then branch on `verdict`: continue on `allow`, send `review` to a person, and quarantine or reject `block`.

## Limits

The module reads a file's structure; it doesn't run anything or recognise known malware. It reads ZIP-based files (including Office files) but not the contents of 7-Zip, RAR or tar archives, encrypted entries or password-protected documents; unpack them with the Archive step and check each file. Scripts are recognised by how they start, so a script with no recognisable first line is reported as plain text.

## Build and test

```sh
../build.sh file-type-checker
docker run --rm -v "$PWD":/src -w /src rust:1-slim cargo test --lib
```

`test/sample.json` is a ready input for trying the module in a flow or with `../test/call.py`.
