# ocr-text

Reads the text in a scanned or rendered document page: invoices, delivery notes, statements, faxes and forms. It returns the text in reading order, plus every line with its position and a confidence score. A flow can then pull fields out of the scan with `key-value-extractor`, send low-confidence pages to a person, or pass the text to an AI step. The OCR engine runs inside the module, so the image never leaves the step.

Use it for document pages that ReadDocument or `pdf-to-json` mark as having no text (`needs_ocr`, `has_text: false`).

## Input

Any JSON that contains the image as base64: PNG, JPEG or TIFF, including black-and-white fax TIFFs. The module finds the first string that starts like one of these, or a `data:image/...;base64,` URL, wherever it sits in the input.

```json
{ "invoice_id": 7, "attachment": { "content": "iVBORw0KGgoAAAANSUhEUgAABqQAAAiYAQAAAAB..." } }
```

| Key | Meaning | Default |
|---|---|---|
| `layout` | `"block"`: the page is one block of text, read top to bottom. `"auto"` (experimental): find the columns and text blocks first. It can fail or run without end on some layouts, so set a step timeout and prefer `"block"`. `"line"`: the image is a single line of text. | `"block"` |

One image per record. An array of records gives an array of results.

## Output

```json
{
  "ok": true,
  "source_field": "attachment.content",
  "width": 1700,
  "height": 2200,
  "layout": "block",
  "text": "Northwind Supply Co.  Invoice INV-20417\nInvoice date: 2026-11-28  Due date: 2026-12-28\nItem  Qty  Unit price  Amount\nHex bolt M8 x 40, zinc  500  0.42  210.00\n...",
  "lines": [
    { "text": "Northwind Supply Co.  Invoice INV-20417", "score": 0.946, "box": [202, 206, 722, 232] }
  ]
}
```

- `text` has one line per row of text. Words are joined with one space. Where the gap between two words is wider than the text is tall, as between table columns or the two halves of a header line, they are joined with two spaces. `key-value-extractor` reads tables and label/value pairs from those gaps.
- `lines` are in reading order. `score` is the average word confidence from 0 to 1. `box` is `[x0, y0, x1, y1]` in pixels.

On failure it returns `{"ok": false, "error": "..."}`, for example when no image is found, the image can't be decoded or it is a WebP.

## Accuracy

We rendered a one-page invoice on US Letter at 200 and 300 DPI with 8, 10 and 12 pt text. The invoice had header fields, a line-item table and dense paragraphs. Each size was made three ways: clean, like a scan (grey paper, blur, noise, JPEG), and like a scan tilted by 0.6 to 0.8 degrees. Each page went through the module, and we compared its text with the text on the page.

| Page | Words wrong, 8 pt | 10 pt | 12 pt |
|---|---|---|---|
| Clean, 200 DPI | 0.7% | 0% | 0% |
| Clean, 300 DPI | 0% | 0% | 0% |
| Scan, 200 DPI | 1.6% | 0.6% | 0.3% |
| Scan, 300 DPI | 0.1% | 0.4% | 0.3% |
| Tilted scan, 200 DPI | 2.0% | 0.9% | 0% |
| Tilted scan, 300 DPI | 0.3% | 0.6% | 0.3% |

That is 0.45% of words wrong on average with `"layout": "block"`, and 0.50% with `"auto"`. The errors are mostly one letter in a word ("zine" for "zinc", "Spm" for "5pm") or a missing comma at the end of a line.

Followed by `key-value-extractor`, all seven header fields came out right on all 18 pages: invoice number, both dates, PO number, terms, account and total. The line-item table came out with all five items on 17 of the 18 pages. On the small-text tilted scan at 300 DPI, one item was missing from the table.

A dense Letter page took 0.7 to 2 seconds with `"block"` and 1.2 to 3.6 seconds with `"auto"` in our local test. A table crop or a short page took well under a second.

## 1,000 invoices

We also generated 1,000 invoices from 25 vendor layouts and read each one as a clean image, an office scan and a noisy fax. Each page went through `ocr-text` (`"layout": "block"`) and `key-value-extractor`, then through the checks an accounts payable team would run: amounts add up, the due date is after the invoice date, the invoice number matches the vendor's usual format, and the PO is on the open order list. An invoice goes straight through when all ten header fields (vendor, invoice and PO numbers, both dates, subtotal, discount, shipping, tax and total) are right and no check flags it.

| Page | Straight through, all fields right | Flagged for a person | Wrong and not flagged | Seconds per page |
|---|---|---|---|---|
| Clean image | 89.5% | 10.5% | 0% | 0.61 |
| Office scan | 83.7% | 14.6% | 1.7% | 0.43 |
| Fax | 65.4% | 32.2% | 2.4% | 0.45 |

None of the 3,000 pages failed. Most of what went through unflagged was a PO number left blank. Line items are harder than header fields: every row was right on 65% of the clean invoices and about 30% of the scans and faxes.

## Limits

- English text: Latin letters, digits and common punctuation.
- Printed text on document pages. Handwriting is not supported, and photos with uneven light, coloured backgrounds or text at odd angles read poorly.
- A slightly tilted page reads well (our tilted test pages were off by under a degree). Pages turned sideways or upside down are not straightened.
- Images up to 40 megapixels (a Letter page at 600 DPI). The size is checked before the image is decoded.
- One image per call. A multi-page TIFF gives its first page; send a multi-page scan one page at a time.
- Text 8 pt or larger at 200 DPI or more. For the best results, scan at 300 DPI.

## Use it in a Neblex flow

1. Download `ocr-text.wasm` from the [latest release](https://github.com/neblexhq/neblex-wasm-modules/releases/latest).
2. In Neblex, open **Custom Integrations**, choose **Add Sandboxed Module** and upload the file. Name it `ocr-text`.
3. Add a step that uses the module's **Run module** operation after a mail, storage, form or API step that returns an image as base64. Map the record as it is: the module finds the image wherever it sits.
4. To pull fields out of a scanned invoice, add a `key-value-extractor` step after it, map its `text` to the OCR step's `text`, and list the fields you want. Route records with a non-empty `missing` list, or with low line scores, to a person or an AI step.

## Engine

The module runs [tesseract-core](https://tangled.org/hammerklavier.tngl.sh/tesseract-rust) (Apache License 2.0), a pure-Rust port of the Tesseract 5 OCR engine. We fixed several page-layout bugs in it and sped up its LSTM code; the changed copy is in [`vendor/tesseract-core-5.5.3-0`](../vendor/tesseract-core-5.5.3-0), with every change listed in [`vendor/tesseract-core-5.5.3-0.patch`](../vendor/tesseract-core-5.5.3-0.patch). We reported the bugs upstream in [issue 3](https://tangled.org/hammerklavier.tngl.sh/tesseract-rust/issues/3). The English LSTM model (`eng.traineddata`, Apache License 2.0) comes from the [tessdata_fast](https://github.com/tesseract-ocr/tessdata_fast) set and is embedded in the module.

## Build and test

```sh
../build.sh ocr-text
```

The module is built with WebAssembly SIMD (`-C target-feature=+simd128`, set in `.rustflags`), which makes it about twice as fast. The Neblex runtime supports it. `test/sample.json`, an invoice page rendered at 200 DPI, is a ready input for trying the module in a flow.
