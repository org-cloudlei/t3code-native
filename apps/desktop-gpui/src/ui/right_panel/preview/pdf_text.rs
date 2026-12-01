//! Find in PDF (`PdfViewer`'s search and `pdfLayout.ts`): each page's text as the runs its
//! show-text operations drew, read through hayro's interpreter with a device that keeps only
//! glyphs, and the matching rules pdf.js's own find uses.

use hayro::hayro_interpret::font::GlyphRun;
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::kurbo::{Affine, BezPath, Point, Rect};
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, TransformExt,
};
use hayro::hayro_syntax::page::Page;

/// `MAX_FIND_TEXT`.
pub const MAX_FIND_TEXT: usize = 4 * 1024 * 1024;

/// One run of text and where it sits, as fractions of the page; and each glyph's end in the
/// text with its left and right edges.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub text: String,
    pub bounds: [f32; 4],
    pub glyphs: Vec<(usize, f32, f32)>,
}

/// A run as the device drew it: its text, box, origin, size and glyphs in device pixels.
type Drawn = (String, Rect, Point, f64, Vec<(usize, f64, f64)>);

#[derive(Default)]
struct Glyphs {
    runs: Vec<Drawn>,
}

impl<'a> Device<'a> for Glyphs {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        let glyphs = run.glyphs();
        let mut text = String::new();
        let mut bounds: Option<Rect> = None;
        let mut origin = None;
        let mut size = 0f64;
        let mut pieces = Vec::new();
        for (index, glyph) in glyphs.iter().enumerate() {
            let full = props.transform * glyph.transform();
            match glyph.as_unicode() {
                Some(BfString::Char(c)) => text.push(c),
                Some(BfString::String(s)) => text.push_str(&s),
                None => continue,
            }
            let start = full * Point::ZERO;
            let em = (full * Point::new(0., 1000.) - start).hypot();
            let end = glyphs
                .get(index + 1)
                .map(|next| (props.transform * next.transform()) * Point::ZERO)
                .filter(|next| (next.y - start.y).abs() < em * 0.5 && next.x > start.x)
                .unwrap_or_else(|| full * Point::new(500., 0.));
            let top = full * Point::new(0., 800.);
            let bottom = full * Point::new(0., -200.);
            let rect = Rect::from_points(top, bottom).union_pt(end).union_pt(start);
            pieces.push((text.len(), start.x.min(end.x), start.x.max(end.x)));
            bounds = Some(bounds.map_or(rect, |b| b.union(rect)));
            origin.get_or_insert(start);
            size = size.max(em);
        }
        if let (Some(bounds), Some(origin)) = (bounds, origin)
            && !text.is_empty()
        {
            self.runs.push((text, bounds, origin, size, pieces));
        }
    }
}

/// The page's runs, with line ends where the text moved to another line (pdf.js's `hasEOL`)
/// and spaces where it jumped along one.
pub fn page_runs(page: &Page<'_>) -> Vec<Run> {
    let (width, height) = page.render_dimensions();
    let transform: Affine = page.initial_transform(true).to_kurbo();
    let cache = InterpreterCache::new();
    let mut context = Context::new(
        transform,
        Rect::new(0., 0., f64::from(width), f64::from(height)),
        &cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut device = Glyphs::default();
    hayro::hayro_interpret::interpret_page(page, &mut context, &mut device);
    let mut runs: Vec<Run> = Vec::with_capacity(device.runs.len());
    let mut previous: Option<(Rect, Point, f64)> = None;
    let (w, h) = (f64::from(width).max(1.), f64::from(height).max(1.));
    for (mut text, bounds, origin, size, pieces) in device.runs {
        let mut shift = 0;
        if let Some((last_bounds, last_origin, last_size)) = previous {
            let size = size.max(last_size).max(1.);
            if (origin.y - last_origin.y).abs() > size * 0.5 {
                if let Some(last) = runs.last_mut() {
                    last.text.push('\n');
                    if let Some(glyph) = last.glyphs.last_mut() {
                        glyph.0 = last.text.len();
                    }
                }
            } else if origin.x - last_bounds.x1 > size * 0.15
                && !text.starts_with(char::is_whitespace)
                && !runs.last().is_some_and(|r| r.text.ends_with(char::is_whitespace))
            {
                text.insert(0, ' ');
                shift = 1;
            }
        }
        previous = Some((bounds, origin, size));
        runs.push(Run {
            text,
            bounds: [
                (bounds.x0 / w) as f32,
                (bounds.y0 / h) as f32,
                (bounds.x1 / w) as f32,
                (bounds.y1 / h) as f32,
            ],
            glyphs: pieces
                .into_iter()
                .map(|(end, x0, x1)| (end + shift, (x0 / w) as f32, (x1 / w) as f32))
                .collect(),
        });
    }
    runs
}

/// The runs as the page's selectable text: each glyph a piece on its run's line.
pub fn selectable(runs: &[Run]) -> super::text_layer::PageText {
    let mut text = String::new();
    let mut pieces = Vec::new();
    for run in runs {
        let base = text.len();
        text.push_str(&run.text);
        for (end, x0, x1) in &run.glyphs {
            pieces.push((base + end, [*x0, run.bounds[1], *x1, run.bounds[3]]));
        }
        if let Some(last) = pieces.last_mut() {
            last.0 = text.len();
        }
    }
    super::text_layer::PageText { text, pieces }
}

/// `foldPdfFindCharacters`: lowercase, final sigma as sigma, curly quotes as straight ones.
fn fold(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| match c {
            'ς' => 'σ',
            '\u{2018}'..='\u{201b}' => '\'',
            '\u{201c}'..='\u{201f}' => '"',
            other => other,
        })
        .collect()
}

fn needle(query: &str) -> String {
    let folded = fold(query);
    let mut out = String::new();
    let mut space = false;
    for c in folded.chars() {
        if c.is_whitespace() {
            if !space {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(c);
            space = false;
        }
    }
    out
}

/// `pdfFindText`: the runs as one searchable string, each character's run beside it.
fn find_text(runs: &[&str]) -> (Vec<char>, Vec<usize>) {
    let chars: Vec<(char, usize)> = runs
        .iter()
        .enumerate()
        .flat_map(|(index, run)| fold(run).chars().map(move |c| (c, index)).collect::<Vec<_>>())
        .collect();
    let mut text = Vec::new();
    let mut owner = Vec::new();
    let mut last = '\0';
    let mut index = 0;
    while index < chars.len() {
        let (c, run) = chars[index];
        if c.is_whitespace() {
            if text.last() != Some(&' ') {
                text.push(' ');
                last = ' ';
                owner.push(run);
            }
        } else if c == '-'
            && chars.get(index + 1).map(|(c, _)| *c) == Some('\n')
            && last.is_alphabetic()
            && chars.get(index + 2).is_some_and(|(c, _)| c.is_alphabetic())
        {
            index += 1;
        } else {
            text.push(c);
            last = c;
            owner.push(run);
        }
        index += 1;
    }
    (text, owner)
}

/// `pdfFindIncludes`.
pub fn includes(text: &str, query: &str) -> bool {
    let needle: Vec<char> = needle(query).chars().collect();
    if needle.iter().all(|c| *c == ' ') {
        return false;
    }
    let (haystack, _) = find_text(&[text]);
    haystack.windows(needle.len()).any(|window| window == needle.as_slice())
}

/// `pdfFindMatchRuns`: which runs hold part of a match.
pub fn match_runs(runs: &[&str], query: &str) -> Vec<bool> {
    let needle: Vec<char> = needle(query).chars().collect();
    let mut hits = vec![false; runs.len()];
    if needle.iter().all(|c| *c == ' ') {
        return hits;
    }
    let (text, owner) = find_text(runs);
    let mut at = 0;
    while at + needle.len() <= text.len() {
        if text[at..at + needle.len()] == needle[..] {
            for index in at..at + needle.len() {
                hits[owner[index]] = true;
            }
            at += needle.len();
        } else {
            at += 1;
        }
    }
    hits
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{includes, match_runs, page_runs};

    /// A PDF of Helvetica lines, a page per list.
    pub(crate) fn fixture(pages: &[&[&str]]) -> Vec<u8> {
        let mut objects: Vec<String> = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            format!(
                "<< /Type /Pages /Kids [{}] /Count {} >>",
                (0..pages.len()).map(|i| format!("{} 0 R", 3 + i * 2)).collect::<Vec<_>>().join(" "),
                pages.len()
            ),
        ];
        let font = 3 + pages.len() * 2;
        for (index, lines) in pages.iter().enumerate() {
            let body: Vec<String> = lines.iter().map(|line| format!("({line}) Tj T*")).collect();
            let content = format!("BT /F1 18 Tf 72 720 Td 22 TL\n{}\nET", body.join("\n"));
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 {font} 0 R >> >> /Contents {} 0 R >>",
                4 + index * 2
            ));
            objects.push(format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()));
        }
        objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into());
        let mut out = String::from("%PDF-1.4\n");
        let mut offsets = Vec::new();
        for (number, object) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.push_str(&format!("{} 0 obj\n{object}\nendobj\n", number + 1));
        }
        let xref = out.len();
        out.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1));
        for offset in offsets {
            out.push_str(&format!("{offset:010} 00000 n \n"));
        }
        out.push_str(&format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        ));
        out.into_bytes()
    }

    #[test]
    fn page_text_reads_runs_and_line_ends() {
        let bytes = fixture(&[&["Annual report", "Revenue grew."], &["Quarterly outlook", "Risk and budget."]]);
        let pdf = hayro::hayro_syntax::Pdf::new(std::sync::Arc::new(bytes)).unwrap();
        let pages = pdf.pages();
        let first: String = page_runs(&pages[0]).iter().map(|r| r.text.as_str()).collect();
        assert_eq!(first, "Annual report\nRevenue grew.");
        let runs = page_runs(&pages[1]);
        let text: String = runs.iter().map(|r| r.text.as_str()).collect();
        assert!(includes(&text, "quarterly OUTLOOK"));
        assert!(!includes(&first, "budget"));
        let [x0, y0, x1, y1] = runs[0].bounds;
        assert!(x0 > 0.1 && x0 < 0.13 && x1 > x0 && y0 < y1 && y1 < 0.12, "{:?}", runs[0].bounds);
        let page = super::selectable(&runs);
        assert_eq!(page.text, "Quarterly outlook\nRisk and budget.");
        assert_eq!(page.pieces.len(), page.text.chars().count() - 1);
        assert_eq!(page.pieces.last().map(|p| p.0), Some(page.text.len()));
        let lefts: Vec<f32> = page.pieces.iter().take(9).map(|p| p.1[0]).collect();
        assert!(lefts.windows(2).all(|w| w[1] > w[0]), "{lefts:?}");
    }

    #[test]
    fn matches_cross_runs_like_pdf_js() {
        assert_eq!(
            match_runs(&["Quarter", "ly outlook", " for Q3"], "quarterly OUTLOOK"),
            [true, true, false]
        );
        assert_eq!(
            match_runs(&["risk", " and ", "budget", " ", "Risk"], "risk"),
            [true, false, false, false, true]
        );
        assert_eq!(
            match_runs(&["Q3 quarterly", "\n", "outlook", " ahead"], "quarterly outlook"),
            [true, true, true, false]
        );
        assert_eq!(match_runs(&["the quar-", "\n", "terly report"], "quarterly"), [true, false, true]);
        assert_eq!(
            match_runs(&["\u{10400}-", "\n", "\u{10401}"], "\u{10400}\u{10401}"),
            [true, false, true]
        );
        assert_eq!(match_runs(&["Ο", "Σ"], "ΟΣ"), [true, true]);
    }

    #[test]
    fn pages_are_checked_with_the_same_rules() {
        let page = "Q3 quarterly\noutlook ahead, the quar-\nterly report";
        assert!(includes(page, "Quarterly  OUTLOOK"));
        assert!(includes(page, "quarterly report"));
        assert!(!includes(page, "bud-get"));
        assert!(!includes(page, " "));
        assert!(includes("ΟΣ", "οσ"));
        assert!(includes("\u{201c}Quoted\u{201d}", "\"quoted\""));
    }
}
