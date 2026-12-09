---
name: odesk-demo-video
description: Turn a plain-words description of an Odoo demo (scope, apps, products, flows) into a narrated, subtitled video, with an editable scenario that can be replayed.
---

# Odoo demo video

The person asking is a business analyst or a salesperson, not a developer. They describe a demo in business words. You
build it end to end and hand back video files they can share. Speak to them in plain words: no selectors, no YAML,
no command lines in your messages unless they ask.

The kit is in the folder that holds this file (`KIT` below): `odesk_demo.py` records the video. Run it with
`python3` (odev's Python: it has Playwright and PyYAML). Work in a `demo/` folder of the conversation's working
directory and leave every output there.

## Steps

1. **Understand the brief.** Scope and audience, apps, products, the flows to show, language, voice, outputs. If
   something essential is missing (which flow, which version of Odoo), ask once; otherwise choose sensible defaults
   and say which.
2. **Prepare the database.**
   - Use the conversation's database if it has one (`$PGDATABASE`). Otherwise create one:
     `odev create -f -V <version> demo -i <modules>`. Default to the latest stable version.
   - If the demo is in French (or any language other than English), install that language and set it on the admin
     user, so that the screens match the voice.
   - Create believable data with a script you keep, `demo/data.py`, run through `odev shell <db> --script`. Include
     company name and logo if given, customers, products with prices, and whatever the flows need (stock,
     pricelists…). Real-looking names, never "Test 1".
3. **Start Odoo**, in the background and without `--stop-after-init`:
   `odev run <db> --http-port 8069 --log-level=warn`. Wait until `http://127.0.0.1:8069/web/login` answers.
4. **Write `demo/demo.yaml`** (format below). One scene per step of the story, 5 to 15 seconds each.
5. **Check it:** `python3 KIT/odesk_demo.py check demo/demo.yaml`. It replays the steps fast and stops at the first
   one that fails, with a screenshot (`demo/out/check-failed.png`). Look at the screenshot, fix the step, run it
   again until every scene passes. Add `- shot: name` steps to see a screen while you write.
6. **Render:** `python3 KIT/odesk_demo.py render demo/demo.yaml`. This takes about the length of the video plus a
   minute.
7. **Look at the result before handing it over.** Extract a few frames, then open them and check the screens, the
   subtitles and the cards:
   `ffmpeg -v error -ss <seconds> -i demo/out/<name>.mp4 -frames:v 1 demo/out/frame-<seconds>.png`.
8. **Hand it over.** Give the full path of each file and one line on what it is. Then say they can ask for changes
   in their own words, for example "slower", "another voice", "add the invoice", "English version", "without
   subtitles". Each change means editing `demo.yaml` and rendering again.

## Narration

- Narration is written for the audience in the brief: business benefits and what happens, not where to click.
- Each scene gets 1 or 2 short sentences, at most about 25 words. The scene lasts at least as long as its voice.
- Use the language of the demo. Write numbers and names as they should be spoken.
- No jargon (record, many2one, form view…). Use "the quotation", "the customer", "one click".

## `demo.yaml`

```yaml
title: From quotation to invoice # also the file name
language: en # en, fr, … (voice and subtitles)
url: http://127.0.0.1:8069
db: demo
login: admin
password: admin
viewport: 1920x1080 # video size
pace: 0.7 # seconds between steps: higher is calmer
voice: auto # auto | piper[:voice] | espeak[:lang] | say[:voice] (macOS) | none
outputs: [subtitled, clean, srt, cards] # see below
footer: Acme × Odoo # small text on the cards (optional)
intro: # opening card (when outputs has cards)
  title: From quotation to invoice
  subtitle: Sales and Invoicing
  bullets: [Quote in a minute, Confirm in one click, Invoice right away]
  narration: Let's see how a salesperson turns a request into an invoice.
scenes:
  - title: Create a quotation # for you and the timeline; not shown
    open: /odoo/sales # page loaded before the scene starts (optional)
    narration: The salesperson creates a quotation for Azure Interior.
    steps:
      - button: New
      - pick: { field: partner_id, value: Azure }
      - highlight: { field: partner_id, seconds: 1.5 }
outro:
  title: In short
  bullets: [...]
  narration: ...
```

Outputs, in `demo/out/` (or `--out DIR`):

| key         | file                | what                                          |
| ----------- | ------------------- | --------------------------------------------- |
| `subtitled` | `<title>.mp4`       | video with the subtitles drawn in, to share   |
| `clean`     | `<title>-clean.mp4` | the same video without subtitles              |
| `srt`       | `<title>.srt`       | subtitles file (on/off in players, translate) |
| `voice`     | `<title>-voice.wav` | the voice-over alone                          |
| `cards`     | –                   | adds the intro and outro cards                |

### Steps

Where a step takes a target, the target can be:

- A Playwright selector string (`"div[name=order_line] .o_data_row"`, `"text=Add a product"`).
- `{field: name}` for the input of the Odoo field `name`.
- `{button: Label}` for a button by its label; add `exact: true` to match the whole label.
- `{text: …}` for any visible text.
- `{selector: …}`.

| step                                       | does                                                                                 |
| ------------------------------------------ | ------------------------------------------------------------------------------------ |
| `goto: /odoo/action-…`                     | open a URL (relative to `url`)                                                       |
| `menu: Sales > Orders > Quotations`        | open an app from the home screen, then top-bar menus                                 |
| `click: <target>`                          | move the cursor there and click                                                      |
| `button: New` or `button: {button: …}`     | click a button by its label                                                          |
| `fill: {field: name, value: …}`            | type into a field, visibly (also `selector:`)                                        |
| `pick: {field: partner_id, value: Azure}`  | many2one: type, then click the suggestion (`choose:` if the suggestion text differs) |
| `select: {selector: …, value: …}`          | choose in a native `<select>`                                                        |
| `press: Enter`                             | a key                                                                                |
| `save:`                                    | the form's save button                                                               |
| `highlight: <target>` or `{…, seconds: 2}` | frame an element and dim the rest, to point at a result                              |
| `wait: <target>`                           | wait until it is visible                                                             |
| `scroll: 400` or `scroll: <target>`        | scroll by pixels, or to an element                                                   |
| `pause: 1.5`                               | let the viewer look                                                                  |
| `shot: name`                               | screenshot into `demo/out/shots/` during `check` only                                |

Tips for steps that hold up:

- Prefer `{field: …}` and `{button: …}` to CSS classes, which change between versions.
- Use the labels in the language of the interface.
- In list editors, a "Add a line" click is followed by the `pick`/`fill` of that new line:
  `div[name=order_line] .o_field_widget[name=product_id] input`.
- Open each scene on the right page with `open:` rather than through many clicks, unless the clicks are the point.

## Variants

To compare outputs or voices without editing the scenario, render into another folder:

```
python3 KIT/odesk_demo.py render demo/demo.yaml --out demo/out-espeak --voice espeak
python3 KIT/odesk_demo.py render demo/demo.yaml --out demo/out-nocards --outputs subtitled,srt
python3 KIT/odesk_demo.py render demo/demo.yaml --only 2 --out demo/out-scene2   # one scene, to fix it fast
python3 KIT/odesk_demo.py voices                                                  # voices on this computer
```

## When something is missing

- **No natural voice:** the script falls back to the robotic voice (espeak-ng or macOS `say`), then to subtitles
  only, and says so. Tell the person they can download the natural voice in Odesk → Settings → Demo video.
- **No ffmpeg or browser:** say what is missing in plain words. Do not install system packages yourself.
