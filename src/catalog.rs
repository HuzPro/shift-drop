//! What each wheel offers for the files being dragged.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::naming::stem_ext;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum Kind {
    Image,
    Svg,
    Gif,
    Audio,
    Video,
    Pdf,
    Word,
    Sheet,
    Csv,
    Slides,
    Markdown,
    Html,
    Text,
    Subtitle,
    Archive,
    Folder,
    Other,
}

const RAW: &[&str] = &[
    "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "dng", "orf", "rw2", "raf", "pef", "srw", "x3f", "erf",
    "3fr", "mef", "mos", "kdc", "dcr", "iiq",
];

pub fn kind_of(path: &Path) -> Kind {
    if path.is_dir() {
        return Kind::Folder;
    }
    kind_of_ext(&stem_ext(path).1)
}

pub fn kind_of_ext(ext: &str) -> Kind {
    match ext {
        "jpg" | "jpeg" | "jpe" | "jfif" | "png" | "webp" | "heic" | "heif" | "hif" | "avif" | "tif" | "tiff"
        | "bmp" | "dib" | "ico" | "jxr" | "wdp" => Kind::Image,
        e if RAW.contains(&e) => Kind::Image,
        "svg" => Kind::Svg,
        "gif" => Kind::Gif,
        "mp3" | "m4a" | "aac" | "wav" | "flac" | "ogg" | "oga" | "opus" | "aif" | "aiff" | "aifc" | "wma" | "amr"
        | "ac3" | "mka" => Kind::Audio,
        "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "wmv" | "flv" | "ts" | "mts" | "m2ts" | "mpg" | "mpeg"
        | "3gp" | "ogv" => Kind::Video,
        "pdf" => Kind::Pdf,
        "docx" | "doc" | "docm" | "dotx" | "odt" | "rtf" => Kind::Word,
        "xlsx" | "xlsm" | "xls" | "ods" => Kind::Sheet,
        "csv" | "tsv" => Kind::Csv,
        "pptx" | "pptm" | "ppt" | "odp" => Kind::Slides,
        "md" | "markdown" => Kind::Markdown,
        "html" | "htm" => Kind::Html,
        "txt" | "log" => Kind::Text,
        "srt" | "vtt" => Kind::Subtitle,
        "zip" | "tar" | "gz" | "tgz" | "tar.gz" | "tar.bz2" | "tar.xz" | "tar.zst" | "7z" | "rar" => Kind::Archive,
        _ => Kind::Other,
    }
}

/// Output formats a Convert wedge can produce.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum Format {
    Jpg,
    Png,
    Webp,
    Avif,
    Heic,
    Tiff,
    Bmp,
    Ico,
    Pdf,
    Gif,
    Mp4,
    Mov,
    Mkv,
    Webm,
    Avi,
    Wmv,
    Mp3,
    M4a,
    Wav,
    Flac,
    Ogg,
    Opus,
    Aiff,
    Wma,
    Docx,
    Odt,
    Rtf,
    Txt,
    Html,
    Md,
    Xlsx,
    Ods,
    Csv,
    Tsv,
    Pptx,
    Srt,
    Vtt,
    Zip,
    Tar,
    TarGz,
}

impl Format {
    pub fn ext(self) -> &'static str {
        use Format::*;
        match self {
            Jpg => "jpg",
            Png => "png",
            Webp => "webp",
            Avif => "avif",
            Heic => "heic",
            Tiff => "tiff",
            Bmp => "bmp",
            Ico => "ico",
            Pdf => "pdf",
            Gif => "gif",
            Mp4 => "mp4",
            Mov => "mov",
            Mkv => "mkv",
            Webm => "webm",
            Avi => "avi",
            Wmv => "wmv",
            Mp3 => "mp3",
            M4a => "m4a",
            Wav => "wav",
            Flac => "flac",
            Ogg => "ogg",
            Opus => "opus",
            Aiff => "aiff",
            Wma => "wma",
            Docx => "docx",
            Odt => "odt",
            Rtf => "rtf",
            Txt => "txt",
            Html => "html",
            Md => "md",
            Xlsx => "xlsx",
            Ods => "ods",
            Csv => "csv",
            Tsv => "tsv",
            Pptx => "pptx",
            Srt => "srt",
            Vtt => "vtt",
            Zip => "zip",
            Tar => "tar",
            TarGz => "tar.gz",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::TarGz => "GZIP",
            Format::Md => "MD",
            f => {
                // every other label is the extension in caps
                const CAPS: &[(&str, &str)] = &[
                    ("jpg", "JPG"), ("png", "PNG"), ("webp", "WEBP"), ("avif", "AVIF"), ("heic", "HEIC"),
                    ("tiff", "TIFF"), ("bmp", "BMP"), ("ico", "ICO"), ("pdf", "PDF"), ("gif", "GIF"),
                    ("mp4", "MP4"), ("mov", "MOV"), ("mkv", "MKV"), ("webm", "WEBM"), ("avi", "AVI"),
                    ("wmv", "WMV"), ("mp3", "MP3"), ("m4a", "M4A"), ("wav", "WAV"), ("flac", "FLAC"),
                    ("ogg", "OGG"), ("opus", "OPUS"), ("aiff", "AIFF"), ("wma", "WMA"), ("docx", "DOCX"),
                    ("odt", "ODT"), ("rtf", "RTF"), ("txt", "TXT"), ("html", "HTML"), ("xlsx", "XLSX"),
                    ("ods", "ODS"), ("csv", "CSV"), ("tsv", "TSV"), ("pptx", "PPTX"), ("srt", "SRT"),
                    ("vtt", "VTT"), ("zip", "ZIP"), ("tar", "TAR"),
                ];
                CAPS.iter().find(|(e, _)| *e == f.ext()).map(|(_, l)| *l).unwrap_or("?")
            }
        }
    }

    /// Does a file with this extension already count as this format?
    pub fn matches_ext(self, ext: &str) -> bool {
        use Format::*;
        match self {
            Jpg => matches!(ext, "jpg" | "jpeg" | "jpe" | "jfif"),
            Tiff => matches!(ext, "tif" | "tiff"),
            Heic => matches!(ext, "heic" | "heif" | "hif"),
            Aiff => matches!(ext, "aif" | "aiff" | "aifc"),
            Ogg => matches!(ext, "ogg" | "oga"),
            Html => matches!(ext, "html" | "htm"),
            Md => matches!(ext, "md" | "markdown"),
            TarGz => matches!(ext, "tar.gz" | "tgz" | "gz"),
            f => f.ext() == ext,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum ToolId {
    Compress,
    Crop,
    Edit,
    Annotate,
    Redact,
    CutOut,
    Metadata,
    CreatePdf,
    Collage,
    Trim,
    Speed,
    Mute,
    Snapshot,
    Split,
    Join,
    Normalize,
    Channels,
    Visualize,
    Bleep,
    Merge,
    Organize,
    Extract,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum ActionId {
    Share,
    Float,
    Copy,
    Move,
    CopyPath,
    Terminal,
    Zip,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum WheelKind {
    Convert,
    Tools,
    Actions,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum WedgeId {
    To(Format),
    Tool(ToolId),
    Action(ActionId),
}

#[derive(Clone, Debug)]
pub struct Wedge {
    pub id: WedgeId,
    /// Short caps text on the petal.
    pub label: &'static str,
    /// Segoe Fluent Icons glyph, or '\0' for formats (they show the label large instead).
    pub icon: char,
    /// What the centre of the wheel says while this petal is highlighted.
    pub title: String,
}

/// What this machine can do; wedges that need something missing are left out.
#[derive(Clone, Copy, Debug, Default)]
pub struct Caps {
    pub heic_encode: bool,
    pub word: bool,
    pub excel: bool,
    pub powerpoint: bool,
    pub cutout_model: bool,
}

impl Caps {
    pub fn office_docs(&self) -> bool {
        self.word
    }
}

fn convert_targets(kind: Kind, caps: &Caps) -> Vec<Format> {
    use Format::*;
    match kind {
        Kind::Image => {
            let mut v = vec![Jpg, Png, Webp, Avif];
            if caps.heic_encode {
                v.push(Heic);
            }
            v.extend([Tiff, Bmp, Ico, Pdf]);
            v
        }
        Kind::Svg => vec![Png, Jpg, Webp, Pdf, Ico],
        Kind::Gif => vec![Mp4, Mov, Mkv, Webm, Avi, Webp],
        Kind::Audio => vec![Mp3, M4a, Wav, Flac, Ogg, Opus, Aiff, Wma],
        Kind::Video => vec![Mp4, Mov, Mkv, Webm, Avi, Wmv, Gif, Mp3],
        // ponytail: no PDF -> DOCX yet; hidden Word stalls on PDF reflow. Add it back once that converts reliably.
        Kind::Pdf => vec![Jpg, Png, Webp, Txt, Md],
        Kind::Word if caps.word => vec![Pdf, Docx, Odt, Rtf, Txt, Html, Md],
        Kind::Sheet if caps.excel => vec![Xlsx, Ods, Csv, Tsv, Pdf],
        Kind::Csv => {
            let mut v = vec![Csv, Tsv];
            if caps.excel {
                v.extend([Xlsx, Ods, Pdf]);
            }
            v
        }
        Kind::Slides if caps.powerpoint => vec![Pdf, Pptx, Png, Jpg],
        Kind::Markdown => with_word(vec![Html, Pdf, Txt], caps),
        Kind::Html => with_word(vec![Pdf, Md, Txt], caps),
        Kind::Text => with_word(vec![Pdf, Md, Html], caps),
        Kind::Subtitle => vec![Srt, Vtt, Txt],
        Kind::Archive => vec![Zip, Tar, TarGz],
        Kind::Folder => vec![Zip],
        _ => vec![],
    }
}

fn with_word(mut v: Vec<Format>, caps: &Caps) -> Vec<Format> {
    if caps.word {
        v.push(Format::Docx);
    }
    v
}

/// Targets offered for one file: everything for its kind except the format it already is.
pub fn targets_for(path: &Path, caps: &Caps) -> Vec<Format> {
    let ext = stem_ext(path).1;
    convert_targets(kind_of(path), caps).into_iter().filter(|f| !f.matches_ext(&ext)).collect()
}

fn tools_for(kind: Kind, many: bool, caps: &Caps) -> Vec<ToolId> {
    use ToolId::*;
    let mut v = match (kind, many) {
        (Kind::Image, false) => vec![Compress, Crop, Edit, Annotate, Redact, CutOut, Metadata],
        (Kind::Image, true) => vec![Compress, CreatePdf, Collage, CutOut, Metadata],
        (Kind::Svg, true) => vec![CreatePdf, Collage],
        (Kind::Gif, _) => vec![Compress, Metadata],
        (Kind::Audio, false) => vec![Compress, Trim, Normalize, Channels, Visualize, Bleep, Metadata],
        (Kind::Audio, true) => vec![Compress, Normalize, Join, Metadata],
        (Kind::Video, false) => vec![Compress, Trim, Crop, Speed, Mute, Snapshot, Split, Redact, Metadata],
        (Kind::Video, true) => vec![Compress, Join, Mute, Metadata],
        (Kind::Pdf, false) => vec![Compress, Split, Organize, Redact, Metadata],
        (Kind::Pdf, true) => vec![Merge, Compress, Split, Metadata],
        (Kind::Archive, _) => vec![Extract],
        _ => vec![],
    };
    if !caps.cutout_model {
        v.retain(|t| *t != CutOut);
    }
    v
}

pub fn tool_label(t: ToolId) -> (&'static str, char, &'static str) {
    use ToolId::*;
    // (petal label, Segoe Fluent Icons glyph, centre title)
    match t {
        Compress => ("COMPRESS", '\u{E73F}', "Compress"),
        Crop => ("CROP", '\u{E7A8}', "Crop"),
        Edit => ("EDIT", '\u{E706}', "Edit photo"),
        Annotate => ("ANNOTATE", '\u{E76D}', "Annotate"),
        Redact => ("REDACT", '\u{ED1A}', "Redact"),
        CutOut => ("CUT OUT", '\u{E8C6}', "Remove background"),
        Metadata => ("METADATA", '\u{E8EC}', "Metadata"),
        CreatePdf => ("CREATE PDF", '\u{EA90}', "Create PDF"),
        Collage => ("COLLAGE", '\u{E8A9}', "Collage"),
        Trim => ("TRIM", '\u{E78A}', "Trim"),
        Speed => ("SPEED", '\u{EC4A}', "Change speed"),
        Mute => ("MUTE", '\u{E74F}', "Remove audio"),
        Snapshot => ("SNAPSHOT", '\u{E722}', "Save frames"),
        Split => ("SPLIT", '\u{E8C6}', "Split"),
        Join => ("JOIN", '\u{E71B}', "Join"),
        Normalize => ("NORMALIZE", '\u{E9E9}', "Normalize volume"),
        Channels => ("CHANNELS", '\u{E7F5}', "Audio channels"),
        Visualize => ("VISUALIZE", '\u{E9D9}', "Audio visualizer"),
        Bleep => ("BLEEP", '\u{E7BA}', "Bleep"),
        Merge => ("MERGE", '\u{E71B}', "Merge PDFs"),
        Organize => ("ORGANIZE", '\u{E8FD}', "Organize pages"),
        Extract => ("EXTRACT", '\u{ED25}', "Extract"),
    }
}

pub fn action_label(a: ActionId) -> (&'static str, char, &'static str) {
    use ActionId::*;
    match a {
        Share => ("SHARE", '\u{E72D}', "Share"),
        Float => ("FLOAT", '\u{E718}', "Keep on a shelf"),
        Copy => ("COPY", '\u{E8C8}', "Copy files"),
        Move => ("MOVE", '\u{E8DE}', "Move to folder"),
        CopyPath => ("COPY PATH", '\u{E71B}', "Copy path"),
        Terminal => ("TERMINAL", '\u{E756}', "Open in Terminal"),
        Zip => ("ZIP", '\u{F012}', "Compress to ZIP"),
    }
}

/// The petals for `wheel` given the dragged files. Empty means "nothing to offer" and the wheel
/// shows an explanation instead.
pub fn wedges(wheel: WheelKind, files: &[PathBuf], caps: &Caps) -> Vec<Wedge> {
    if files.is_empty() {
        return vec![];
    }
    match wheel {
        WheelKind::Convert => {
            // keep a target if every file can be converted to it, or already is it
            let all: Vec<Format> = convert_targets(kind_of(&files[0]), caps);
            let shared: Vec<Format> = all
                .into_iter()
                .filter(|f| {
                    files.iter().all(|p| targets_for(p, caps).contains(f) || f.matches_ext(&stem_ext(p).1))
                })
                .filter(|f| !files.iter().all(|p| f.matches_ext(&stem_ext(p).1)))
                .collect();
            shared
                .into_iter()
                .map(|f| Wedge { id: WedgeId::To(f), label: f.label(), icon: '\0', title: format!("Convert to {}", f.label()) })
                .collect()
        }
        WheelKind::Tools => {
            let k = kind_of(&files[0]);
            if files.iter().any(|p| kind_of(p) != k) {
                return vec![];
            }
            tools_for(k, files.len() > 1, caps)
                .into_iter()
                .map(|t| {
                    let (label, icon, title) = tool_label(t);
                    Wedge { id: WedgeId::Tool(t), label, icon, title: title.to_string() }
                })
                .collect()
        }
        WheelKind::Actions => [
            ActionId::Share,
            ActionId::Float,
            ActionId::Copy,
            ActionId::Move,
            ActionId::CopyPath,
            ActionId::Terminal,
            ActionId::Zip,
        ]
        .into_iter()
        .map(|a| {
            let (label, icon, title) = action_label(a);
            Wedge { id: WedgeId::Action(a), label, icon, title: title.to_string() }
        })
        .collect(),
    }
}

/// Shown in the centre when a wheel has no petals.
pub fn empty_message(wheel: WheelKind) -> &'static str {
    match wheel {
        WheelKind::Convert => "No conversions for these files. Tap Alt for file actions.",
        WheelKind::Tools => "No tools for these files. Tap Shift to convert or Alt for actions.",
        WheelKind::Actions => "",
    }
}

/// Tools that open an editor window instead of running straight away.
pub fn opens_editor(tool: ToolId, kind: Kind) -> bool {
    use ToolId::*;
    !matches!(
        (tool, kind),
        (Mute, _) | (Split, Kind::Pdf) | (Extract, _) | (CreatePdf, _) | (CutOut, _) | (Metadata, Kind::Gif)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps() -> Caps {
        Caps { heic_encode: true, word: true, excel: true, powerpoint: true, cutout_model: true }
    }

    fn ids(w: &[Wedge]) -> Vec<WedgeId> {
        w.iter().map(|w| w.id).collect()
    }

    #[test]
    fn a_pdf_offers_images_and_text_but_not_pdf() {
        let w = wedges(WheelKind::Convert, &[PathBuf::from("Page 001.pdf")], &caps());
        assert!(ids(&w).contains(&WedgeId::To(Format::Jpg)));
        assert!(!ids(&w).contains(&WedgeId::To(Format::Pdf)));
        assert_eq!(w[0].title, "Convert to JPG");
    }

    #[test]
    fn a_jpeg_spelled_jpeg_is_not_offered_jpg() {
        let w = wedges(WheelKind::Convert, &[PathBuf::from("IMG_0001.JPEG")], &caps());
        assert!(!ids(&w).contains(&WedgeId::To(Format::Jpg)));
        assert!(ids(&w).contains(&WedgeId::To(Format::Png)));
    }

    #[test]
    fn mixed_jpg_and_png_still_offer_both_formats() {
        let files = [PathBuf::from("a.jpg"), PathBuf::from("b.png")];
        let w = ids(&wedges(WheelKind::Convert, &files, &caps()));
        assert!(w.contains(&WedgeId::To(Format::Jpg)) && w.contains(&WedgeId::To(Format::Png)));
    }

    #[test]
    fn no_wheel_ever_has_more_than_nine_petals() {
        let samples = ["a.jpg", "a.cr2", "a.svg", "a.gif", "a.mp3", "a.mp4", "a.pdf", "a.docx", "a.xlsx", "a.csv", "a.pptx", "a.md", "a.html", "a.txt", "a.srt", "a.zip"];
        for s in samples {
            for many in [1, 3] {
                let files: Vec<PathBuf> = (0..many).map(|i| PathBuf::from(format!("{i}{s}"))).collect();
                for wheel in [WheelKind::Convert, WheelKind::Tools, WheelKind::Actions] {
                    let n = wedges(wheel, &files, &caps()).len();
                    assert!(n <= 9, "{s} x{many} {wheel:?} has {n}");
                }
            }
        }
    }

    #[test]
    fn office_formats_disappear_without_office() {
        let none = Caps::default();
        assert!(wedges(WheelKind::Convert, &[PathBuf::from("report.docx")], &none).is_empty());
        assert!(!ids(&wedges(WheelKind::Convert, &[PathBuf::from("a.pdf")], &none)).contains(&WedgeId::To(Format::Docx)));
        assert!(!ids(&wedges(WheelKind::Convert, &[PathBuf::from("a.pdf")], &caps())).contains(&WedgeId::To(Format::Docx)));
        assert_eq!(ids(&wedges(WheelKind::Convert, &[PathBuf::from("a.csv")], &none)), vec![WedgeId::To(Format::Tsv)]);
    }

    #[test]
    fn tools_depend_on_one_file_or_many() {
        let one = ids(&wedges(WheelKind::Tools, &[PathBuf::from("clip.mov")], &caps()));
        let many = ids(&wedges(WheelKind::Tools, &[PathBuf::from("a.mov"), PathBuf::from("b.mp4")], &caps()));
        assert!(one.contains(&WedgeId::Tool(ToolId::Trim)));
        assert!(many.contains(&WedgeId::Tool(ToolId::Join)) && !many.contains(&WedgeId::Tool(ToolId::Trim)));
    }

    #[test]
    fn mixed_kinds_get_no_tools_but_always_get_actions() {
        let files = [PathBuf::from("a.mp4"), PathBuf::from("b.pdf")];
        assert!(wedges(WheelKind::Tools, &files, &caps()).is_empty());
        assert_eq!(wedges(WheelKind::Actions, &files, &caps()).len(), 7);
    }

    #[test]
    fn archives_with_double_extensions_are_archives() {
        assert_eq!(kind_of(Path::new("site backup.tar.gz")), Kind::Archive);
        assert_eq!(kind_of(Path::new("DSC_0042.NEF")), Kind::Image);
        assert_eq!(kind_of(Path::new("notes")), Kind::Other);
    }
}
