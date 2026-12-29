//! CSV/TSV, Markdown, HTML, plain text and subtitles.

mod webview;

use std::fs;
use std::path::Path;

use encoding_rs::{Encoding, WINDOWS_1252};
use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, TagEnd};

use crate::catalog::{Format, Kind, kind_of_ext};
use crate::naming::{Pending, converted, stem_ext};
use crate::office;
use crate::ops::{Ctx, OpError, OpResult, Outputs};

pub use webview::{Page, html_to_pdf};

pub fn convert(input: &Path, to: Format, ctx: &Ctx) -> OpResult<Outputs> {
    let (stem, ext) = stem_ext(input);
    let text = read_text(input)?;
    ctx.check()?;
    let dir = input.parent().unwrap_or(Path::new("."));
    let write = |s: String| produce(input, to, ctx, |tmp| Ok(fs::write(tmp, s)?));
    match (kind_of_ext(&ext), to) {
        (Kind::Csv, Format::Csv | Format::Tsv) => write(write_delimited(&read_rows(&text, &ext), to)),
        (Kind::Csv, Format::Xlsx | Format::Ods | Format::Pdf) => {
            let rows = read_rows(&text, &ext);
            produce(input, to, ctx, |tmp| office::sheet_from_rows(rows, &stem, to, tmp, ctx))
        }
        (Kind::Subtitle, Format::Srt | Format::Vtt | Format::Txt) => write(write_subtitles(&parse_subtitles(&text)?, to)),
        (Kind::Markdown, Format::Html) => write(markdown_page(&text, &stem, None)),
        (Kind::Markdown, Format::Pdf) => {
            let page = markdown_page(&text, &stem, Some((dir, &mut |p: &Path| file_url(p))));
            produce(input, to, ctx, |tmp| html_to_pdf(Page::Markup(&page), tmp, ctx))
        }
        (Kind::Markdown, Format::Txt) => write(crlf(&markdown_to_text(&text))),
        (Kind::Markdown, Format::Docx) => {
            // Word only loads pictures it can reach by a relative path, so they go beside the page.
            let scratch = office::Scratch::new()?;
            let mut n = 0;
            let mut copy = |p: &Path| {
                n += 1;
                let name = format!("picture{n}.{}", stem_ext(p).1);
                let _ = fs::copy(p, scratch.path().join(&name));
                name
            };
            let page = markdown_page(&text, &stem, Some((dir, &mut copy)));
            produce(input, to, ctx, |tmp| docx_from_markup(&page, &scratch, tmp, ctx))
        }
        (Kind::Html, Format::Pdf) => produce(input, to, ctx, |tmp| html_to_pdf(Page::File(input), tmp, ctx)),
        (Kind::Html, Format::Md) => write(html_to_markdown(&text)),
        (Kind::Html, Format::Txt) => write(crlf(&markdown_to_text(&html_to_markdown(&text)))),
        (Kind::Html, Format::Docx) => produce(input, to, ctx, |tmp| office::html_to_docx(input, tmp, ctx)),
        (Kind::Text, Format::Pdf) => produce(input, to, ctx, |tmp| html_to_pdf(Page::Markup(&text_page(&text, &stem, true)), tmp, ctx)),
        (Kind::Text, Format::Md) => write(text_to_markdown(&text)),
        (Kind::Text, Format::Html) => write(text_page(&text, &stem, false)),
        (Kind::Text, Format::Docx) => {
            let scratch = office::Scratch::new()?;
            produce(input, to, ctx, |tmp| docx_from_markup(&text_page(&text, &stem, false), &scratch, tmp, ctx))
        }
        _ => Err(OpError::Unsupported(format!("ShiftDrop can't turn this file into {}.", to.label()))),
    }
}

fn produce(input: &Path, to: Format, ctx: &Ctx, make: impl FnOnce(&Path) -> OpResult<()>) -> OpResult<Outputs> {
    let p = Pending::new(ctx.dest(converted(input, to.ext())))?;
    make(p.tmp())?;
    Ok(vec![p.commit()?])
}

fn docx_from_markup(html: &str, scratch: &office::Scratch, out: &Path, ctx: &Ctx) -> OpResult<()> {
    let page = scratch.path().join("page.html");
    fs::write(&page, html)?;
    office::html_to_docx(&page, out, ctx)
}

/// UTF-8/UTF-16 by BOM, then UTF-8 if it is valid, else Windows-1252.
pub fn decode(bytes: &[u8]) -> String {
    if let Some((enc, bom)) = Encoding::for_bom(bytes) {
        return enc.decode_without_bom_handling(&bytes[bom..]).0.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => WINDOWS_1252.decode_without_bom_handling(bytes).0.into_owned(),
    }
}

fn read_text(path: &Path) -> OpResult<String> {
    let text = decode(&fs::read(path)?);
    if text.contains('\0') {
        return Err(OpError::BadInput("This doesn't look like a text file.".into()));
    }
    if text.trim().is_empty() {
        return Err(OpError::BadInput("This file is empty.".into()));
    }
    Ok(text)
}

fn crlf(s: &str) -> String {
    s.replace('\n', "\r\n")
}

// ---------------------------------------------------------------- CSV / TSV

fn read_rows(text: &str, ext: &str) -> Vec<Vec<String>> {
    let first = text.lines().next().unwrap_or("");
    if let Some(sep) = first.strip_prefix("sep=").and_then(|s| s.chars().next()) {
        let body = text.split_once('\n').map(|(_, b)| b).unwrap_or("");
        return parse_delimited(body, sep);
    }
    let delim = if ext == "tsv" {
        '\t'
    } else if !first.contains(',') && first.contains(';') {
        ';'
    } else if !first.contains(',') && first.contains('\t') {
        '\t'
    } else {
        ','
    };
    parse_delimited(text, delim)
}

/// RFC 4180, leniently: ragged rows are kept, text after a closing quote is kept, and a quote
/// only opens a quoted field at the start of the field.
pub fn parse_delimited(text: &str, delim: char) -> Vec<Vec<String>> {
    let mut rows = vec![];
    let mut row = vec![];
    let mut field = String::new();
    let mut quoted = false;
    let mut fresh = true;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
        } else if c == '"' && fresh {
            quoted = true;
            fresh = false;
        } else if c == delim {
            row.push(std::mem::take(&mut field));
            fresh = true;
        } else if c == '\r' || c == '\n' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
            fresh = true;
        } else {
            field.push(c);
            fresh = false;
        }
    }
    if !fresh || !row.is_empty() || quoted {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// CSV gets a BOM so Excel reads it as UTF-8; TSV is plain UTF-8. Both use CRLF.
pub(crate) fn write_delimited(rows: &[Vec<String>], to: Format) -> String {
    let (delim, mut s) = if to == Format::Tsv { ('\t', String::new()) } else { (',', String::from('\u{feff}')) };
    for row in rows {
        for (i, f) in row.iter().enumerate() {
            if i > 0 {
                s.push(delim);
            }
            let quote = f.contains([delim, '\r', '\n']) || if delim == ',' { f.contains('"') } else { f.starts_with('"') };
            if quote {
                s.push('"');
                s.push_str(&f.replace('"', "\"\""));
                s.push('"');
            } else {
                s.push_str(f);
            }
        }
        s.push_str("\r\n");
    }
    s
}

// ---------------------------------------------------------------- subtitles

struct Cue {
    start_ms: u64,
    end_ms: u64,
    text: String,
}

fn parse_time(s: &str) -> Option<u64> {
    let (hms, frac) = s.trim().split_once([',', '.']).unwrap_or((s.trim(), "0"));
    let frac: String = frac.chars().take(3).collect();
    if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let ms: u64 = format!("{frac:0<3}").parse().ok()?;
    let parts: Vec<u64> = hms.split(':').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
    let (h, m, s) = match parts[..] {
        [m, s] => (0, m, s),
        [h, m, s] => (h, m, s),
        _ => return None,
    };
    (m < 60 && s < 60).then_some(((h * 60 + m) * 60 + s) * 1000 + ms)
}

fn parse_timing(line: &str) -> Option<(u64, u64)> {
    let (a, b) = line.split_once("-->")?;
    let end = b.split_whitespace().next()?;
    Some((parse_time(a)?, parse_time(end)?))
}

/// SRT or WebVTT. Tolerates CRLF, a BOM, missing blank lines between cues and hours past 99.
fn parse_subtitles(text: &str) -> OpResult<Vec<Cue>> {
    let lines: Vec<&str> = text.trim_start_matches('\u{feff}').lines().collect();
    let timings: Vec<Option<(u64, u64)>> = lines.iter().map(|l| parse_timing(l)).collect();
    let mut cues = vec![];
    let mut i = 0;
    while i < lines.len() {
        let Some((start_ms, end_ms)) = timings[i] else {
            i += 1;
            continue;
        };
        let mut j = i + 1;
        let mut body: Vec<&str> = vec![];
        while j < lines.len() && !lines[j].trim().is_empty() && timings[j].is_none() {
            body.push(lines[j]);
            j += 1;
        }
        if j < lines.len() && timings[j].is_some() && body.last().is_some_and(|l| l.trim().bytes().all(|b| b.is_ascii_digit())) {
            body.pop();
        }
        cues.push(Cue { start_ms, end_ms, text: body.join("\n") });
        i = j;
    }
    if cues.is_empty() {
        return Err(OpError::BadInput("No subtitles were found in this file.".into()));
    }
    Ok(cues)
}

fn timestamp(ms: u64, sep: char) -> String {
    format!("{:02}:{:02}:{:02}{sep}{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

fn entity(s: &str) -> Option<(char, usize)> {
    for (name, c) in [("&amp;", '&'), ("&lt;", '<'), ("&gt;", '>'), ("&nbsp;", '\u{a0}'), ("&lrm;", '\u{200e}'), ("&rlm;", '\u{200f}'), ("&quot;", '"'), ("&apos;", '\'')] {
        if s.starts_with(name) {
            return Some((c, name.len()));
        }
    }
    None
}

/// Cue text for `to`: SRT and VTT keep <i>, <b> and <u>; every other tag and `{\an8}`-style
/// override is dropped. TXT gets the bare words on one line.
fn cue_text(raw: &str, to: Format) -> String {
    let mut s = String::new();
    let mut rest = raw;
    while let Some(c) = rest.chars().next() {
        if let Some(end) = rest.strip_prefix("{\\").and_then(|r| r.find('}')) {
            rest = &rest[end + 3..];
            continue;
        }
        if c == '<'
            && let Some(end) = rest.find('>')
        {
            let tag = &rest[1..end];
            if tag.starts_with(|t: char| t.is_ascii_alphanumeric() || t == '/') {
                let close = tag.starts_with('/');
                let name = tag.trim_start_matches('/').split(['.', ' ']).next().unwrap_or("").to_ascii_lowercase();
                if to != Format::Txt && matches!(name.as_str(), "i" | "b" | "u") {
                    s.push_str(&format!("<{}{name}>", if close { "/" } else { "" }));
                }
                rest = &rest[end + 1..];
                continue;
            }
        }
        let (ch, len) = entity(rest).unwrap_or((c, c.len_utf8()));
        rest = &rest[len..];
        match (to, ch) {
            (Format::Vtt, '&') => s.push_str("&amp;"),
            (Format::Vtt, '<') => s.push_str("&lt;"),
            (Format::Txt, '\n') => s.push(' '),
            _ => s.push(ch),
        }
    }
    let s = s.trim().to_string();
    match to {
        Format::Vtt => s.replace("-->", "->"),
        Format::Srt => s.replace('\n', "\r\n"),
        _ => s.split_whitespace().collect::<Vec<_>>().join(" "),
    }
}

fn write_subtitles(cues: &[Cue], to: Format) -> String {
    let mut out = String::new();
    if to == Format::Vtt {
        out.push_str("WEBVTT\n\n");
    }
    let mut n = 0;
    for c in cues {
        let text = cue_text(&c.text, to);
        if text.is_empty() {
            continue;
        }
        n += 1;
        match to {
            Format::Srt => out.push_str(&format!("{n}\r\n{} --> {}\r\n{text}\r\n\r\n", timestamp(c.start_ms, ','), timestamp(c.end_ms, ','))),
            Format::Vtt => out.push_str(&format!("{} --> {}\n{text}\n\n", timestamp(c.start_ms, '.'), timestamp(c.end_ms, '.'))),
            _ => out.push_str(&format!("{text}\r\n")),
        }
    }
    out
}

// ---------------------------------------------------------------- HTML pages

const CSS: &str = r#":root { color-scheme: light dark; --fg: #1f2328; --bg: #fff; --muted: #59636e; --line: #d1d9e0; --soft: #f6f8fa; --link: #0969da; }
@media screen and (prefers-color-scheme: dark) { :root { --fg: #e6edf3; --bg: #0d1117; --muted: #9198a1; --line: #3d444d; --soft: #151b23; --link: #4493f8; } }
html { background: var(--bg); color: var(--fg); }
body { margin: 0; font: 16px/1.6 "Segoe UI", system-ui, -apple-system, "Helvetica Neue", Arial, sans-serif; overflow-wrap: break-word; }
main { max-width: 46rem; margin: 0 auto; padding: 2rem 1.25rem 4rem; }
h1, h2, h3, h4, h5, h6 { line-height: 1.25; margin: 1.5em 0 .6em; font-weight: 600; }
h1 { font-size: 2em; } h2 { font-size: 1.5em; } h3 { font-size: 1.25em; }
h1, h2 { padding-bottom: .3em; border-bottom: 1px solid var(--line); }
main > :first-child { margin-top: 0; }
p, ul, ol, dl, blockquote, pre, table { margin: 0 0 1em; }
a { color: var(--link); }
code, pre { font-family: "Cascadia Mono", Consolas, ui-monospace, monospace; font-size: .9em; }
code { background: var(--soft); padding: .15em .35em; border-radius: 4px; }
pre { background: var(--soft); padding: 1em; border-radius: 6px; overflow-x: auto; }
pre code { background: none; padding: 0; }
blockquote { margin-left: 0; padding: 0 1em; color: var(--muted); border-left: .25em solid var(--line); }
table { border-collapse: collapse; }
th, td { border: 1px solid var(--line); padding: .4em .8em; }
th { background: var(--soft); }
img { max-width: 100%; }
hr { border: 0; border-top: 1px solid var(--line); margin: 2em 0; }
li:has(> input[type=checkbox]) { list-style: none; }
li > input[type=checkbox] { margin: 0 .5em 0 -1.4em; }
.footnote-definition { font-size: .9em; color: var(--muted); }
.footnote-definition > p { display: inline; }
p.text { white-space: pre-wrap; }
pre.text { white-space: pre-wrap; tab-size: 4; background: none; padding: 0; border-radius: 0; font-size: 10pt; }
@media print { main { max-width: none; padding: 0; } pre, tr, img { break-inside: avoid; } }
"#;

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            _ => o.push(c),
        }
    }
    o
}

fn page(title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{}</title>\n<style>\n{CSS}</style>\n</head>\n<body>\n<main>\n{body}</main>\n</body>\n</html>\n",
        escape(title)
    )
}

/// `file:///C:/My%20Docs/` style URL, percent-encoding everything outside the unreserved set.
pub(crate) fn file_url(path: &Path) -> String {
    let mut url = String::from("file:///");
    for b in path.to_string_lossy().replace('\\', "/").bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/:".contains(&b) {
            url.push(b as char);
        } else {
            url.push_str(&format!("%{b:02X}"));
        }
    }
    url
}

pub(crate) fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn md_options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_FOOTNOTES | Options::ENABLE_GFM
}

/// What a picture's absolute path becomes in the page.
type ImageLink<'a> = &'a mut dyn FnMut(&Path) -> String;

/// A standalone page. With `images_from`, relative image paths are resolved against that folder
/// and replaced by whatever `link` returns for them, so the page still finds its pictures when it
/// is rendered from somewhere else.
fn markdown_page(md: &str, fallback_title: &str, mut images_from: Option<(&Path, ImageLink)>) -> String {
    let mut title: Option<String> = None;
    let mut in_heading = false;
    let events = Parser::new_ext(md, md_options()).map(|ev| match ev {
        Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
            let dest_url = match &mut images_from {
                Some((dir, link)) if !dest_url.contains("://") && !dest_url.starts_with("data:") && !dest_url.starts_with('#') => {
                    let p = percent_decode(&dest_url);
                    let p = Path::new(&p);
                    CowStr::from(link(&if p.is_absolute() { p.to_path_buf() } else { dir.join(p) }))
                }
                _ => dest_url,
            };
            Event::Start(Tag::Image { link_type, dest_url, title, id })
        }
        ev => ev,
    });
    let events: Vec<Event> = events
        .inspect(|ev| match ev {
            Event::Start(Tag::Heading { .. }) if title.is_none() => in_heading = true,
            Event::End(TagEnd::Heading(_)) if in_heading => {
                in_heading = false;
                title.get_or_insert_default();
            }
            Event::Text(t) | Event::Code(t) if in_heading => title.get_or_insert_default().push_str(t),
            _ => {}
        })
        .collect();
    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, events.into_iter());
    let title = title.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| fallback_title.to_string());
    page(&title, &body)
}

/// Plain text as a page: `mono` keeps it monospaced for printing, otherwise one paragraph per
/// blank-line-separated block.
fn text_page(text: &str, title: &str, mono: bool) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let body = if mono {
        format!("<pre class=\"text\">{}</pre>\n", escape(text.trim_end()))
    } else {
        let mut paras: Vec<Vec<&str>> = vec![vec![]];
        for line in text.lines() {
            match paras.last_mut() {
                Some(p) if !line.trim().is_empty() => p.push(line),
                Some(p) if !p.is_empty() => paras.push(vec![]),
                _ => {}
            }
        }
        paras
            .iter()
            .filter(|p| !p.is_empty())
            .map(|p| format!("<p class=\"text\">{}</p>\n", p.iter().map(|l| escape(l)).collect::<Vec<_>>().join("<br>")))
            .collect()
    };
    page(title, &body)
}

// ---------------------------------------------------------------- Markdown and plain text

pub fn html_to_markdown(html: &str) -> String {
    let options = htmd::options::Options {
        bullet_list_marker: htmd::options::BulletListMarker::Dash,
        ul_bullet_spacing: 1,
        ol_number_spacing: 1,
        ..Default::default()
    };
    let md = htmd::HtmlToMarkdown::builder()
        .options(options)
        .skip_tags(vec!["head", "script", "style", "noscript", "template", "img"])
        .build()
        .convert(html)
        .unwrap_or_default();
    let mut md = md.trim().to_string();
    md.push('\n');
    md
}

/// Readable text: paragraphs separated by a blank line, list bullets and numbers kept, links
/// written as `text (url)`.
pub fn markdown_to_text(md: &str) -> String {
    fn block(out: &mut String, in_list: bool) {
        while out.ends_with(' ') {
            out.pop();
        }
        let want = if in_list { "\n" } else { "\n\n" };
        if !out.is_empty() && !out.ends_with(want) {
            out.push('\n');
            if !in_list && !out.ends_with("\n\n") {
                out.push('\n');
            }
        }
    }
    let mut out = String::new();
    let mut lists: Vec<Option<u64>> = vec![];
    let mut links: Vec<String> = vec![];
    for ev in Parser::new_ext(md, md_options()) {
        let in_list = !lists.is_empty();
        match ev {
            Event::Start(Tag::List(start)) => {
                block(&mut out, in_list);
                lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
                block(&mut out, !lists.is_empty());
            }
            Event::Start(Tag::Item) => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&"  ".repeat(lists.len().saturating_sub(1)));
                match lists.last_mut() {
                    Some(Some(n)) => {
                        out.push_str(&format!("{n}. "));
                        *n += 1;
                    }
                    _ => out.push_str("- "),
                }
            }
            Event::Start(Tag::FootnoteDefinition(label)) => {
                block(&mut out, false);
                out.push_str(&format!("[{label}] "));
            }
            Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::CodeBlock
                | TagEnd::BlockQuote(_)
                | TagEnd::Table
                | TagEnd::HtmlBlock
                | TagEnd::FootnoteDefinition,
            ) => block(&mut out, in_list),
            Event::Start(Tag::Link { dest_url, .. }) => links.push(dest_url.to_string()),
            Event::End(TagEnd::Link) => {
                if let Some(url) = links.pop()
                    && !url.is_empty()
                    && !url.starts_with('#')
                    && !out.ends_with(url.trim_start_matches("mailto:"))
                {
                    out.push_str(&format!(" ({url})"));
                }
            }
            Event::End(TagEnd::TableCell) => out.push('\t'),
            Event::End(TagEnd::TableRow | TagEnd::TableHead) => {
                if out.ends_with('\t') {
                    out.pop();
                }
                out.push('\n');
            }
            Event::Text(t) | Event::Code(t) | Event::InlineMath(t) | Event::DisplayMath(t) => out.push_str(&t),
            Event::SoftBreak | Event::HardBreak => out.push('\n'),
            Event::TaskListMarker(done) => out.push_str(if done { "[x] " } else { "[ ] " }),
            Event::FootnoteReference(label) => out.push_str(&format!("[{label}]")),
            Event::Rule => {
                block(&mut out, false);
                out.push_str("----------");
                block(&mut out, false);
            }
            _ => {}
        }
    }
    let mut out = out.trim_end().to_string();
    out.push('\n');
    out
}

/// Plain text as Markdown that renders as the same text: markup characters are escaped, line
/// breaks become hard breaks and indentation is kept.
pub fn text_to_markdown(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        let body = line.trim_start();
        if body.is_empty() {
            out.push('\n');
            continue;
        }
        for c in line[..line.len() - body.len()].chars() {
            out.push_str(if c == '\t' { "&nbsp;&nbsp;&nbsp;&nbsp;" } else { "&nbsp;" });
        }
        let digits = body.bytes().take_while(u8::is_ascii_digit).count();
        for (j, c) in body.char_indices() {
            let at_start = j == 0 && matches!(c, '#' | '-' | '+' | '=' | '>');
            let numbered = j == digits && digits > 0 && matches!(c, '.' | ')');
            let entity = c == '&' && {
                let r = &body[j + 1..];
                let n = r.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'#').count();
                n > 0 && r[n..].starts_with(';')
            };
            if at_start || numbered || entity || matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '|' | '~') {
                out.push('\\');
            }
            out.push(c);
        }
        if lines.get(i + 1).is_some_and(|n| !n.trim().is_empty()) {
            out.push('\\');
        }
        out.push('\n');
    }
    out
}
