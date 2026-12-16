// SPDX-License-Identifier: GPL-3.0-or-later
//
// The PDF printer's output (ADR-0202): a print job's pages, each a picture
// of the page as the program drew it, written as a PDF 1.4 file (ISO
// 32000-1's syntax, which PDF 1.4 shares: a header, numbered objects, a
// cross-reference table and a trailer). Each page is one image XObject
// (DeviceRGB, 8 bits a component, FlateDecode: zlib data, RFC 1950)
// filling a page of the picture's size at the printer's resolution, and a
// content stream drawing it. Text is pels, not searchable text (step one).

use std::fmt::Write as _;

/// One page: its picture, `width` × `height` pels, as zlib-compressed RGB
/// rows top first.
pub struct Page {
    pub width: u32,
    pub height: u32,
    pub zlib_rgb: Vec<u8>,
}

/// A page's RGB rows (top first, 3 bytes a pel) compressed for a [`Page`].
pub fn compress_rgb(rgb: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(rgb, 6)
}

/// A PDF string literal's text: printable ASCII, the delimiters escaped,
/// anything else as `?`.
fn literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('(');
    for c in text.chars().take(255) {
        match c {
            '(' | ')' | '\\' => { out.push('\\'); out.push(c); }
            ' '..='~' => out.push(c),
            _ => out.push('?'),
        }
    }
    out.push(')');
    out
}

/// The PDF file of `pages`, titled `title`, at `dpi` pels an inch.
pub fn document(title: &str, pages: &[Page], dpi: u32) -> Vec<u8> {
    let dpi = f64::from(dpi.max(1));
    let points = |pels: u32| f64::from(pels) * 72.0 / dpi;
    let mut out: Vec<u8> = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets: Vec<usize> = Vec::new();
    // Object numbers: 1 catalog, 2 page tree, 3 info, then per page its
    // page, contents and image.
    let page_obj = |i: usize| 4 + 3 * i;
    let object = |out: &mut Vec<u8>, offsets: &mut Vec<usize>, body: &[u8]| {
        offsets.push(out.len());
        let n = offsets.len();
        out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    object(&mut out, &mut offsets, b"<< /Type /Catalog /Pages 2 0 R >>");
    let mut kids = String::new();
    for i in 0..pages.len() { let _ = write!(kids, "{} 0 R ", page_obj(i)); }
    object(&mut out, &mut offsets, format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.trim_end(), pages.len()).as_bytes());
    object(&mut out, &mut offsets, format!("<< /Title {} /Producer (Warpine) >>", literal(title)).as_bytes());
    for (i, p) in pages.iter().enumerate() {
        let (w, h) = (points(p.width), points(p.height));
        let n = page_obj(i);
        object(&mut out, &mut offsets, format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w:.2} {h:.2}] /Contents {} 0 R /Resources << /XObject << /Im0 {} 0 R >> >> >>",
            n + 1, n + 2).as_bytes());
        let draw = format!("q {w:.2} 0 0 {h:.2} 0 0 cm /Im0 Do Q");
        object(&mut out, &mut offsets, format!("<< /Length {} >>\nstream\n{draw}\nendstream", draw.len()).as_bytes());
        let mut image = format!("<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB \
                                 /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
                                p.width, p.height, p.zlib_rgb.len()).into_bytes();
        image.extend_from_slice(&p.zlib_rgb);
        image.extend_from_slice(b"\nendstream");
        object(&mut out, &mut offsets, &image);
    }
    let xref = out.len();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
    for o in &offsets { let _ = writeln!(table, "{o:010} 00000 n "); }
    let _ = write!(table, "trailer\n<< /Size {} /Root 1 0 R /Info 3 0 R >>\nstartxref\n{xref}\n%%EOF\n", offsets.len() + 1);
    out.extend_from_slice(table.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The file's structure: header, every object where the
    /// cross-reference table says, the page's size in points, the image
    /// data decompressing to the page's pels.
    #[test]
    fn a_page_becomes_a_pdf_with_a_valid_xref() {
        let rgb: Vec<u8> = (0..4 * 2).flat_map(|i| [i as u8, 0, 255]).collect();
        let page = Page { width: 4, height: 2, zlib_rgb: compress_rgb(&rgb) };
        let pdf = document("Report (draft)", &[page], 96);
        assert!(pdf.starts_with(b"%PDF-1.4\n"));
        assert!(pdf.ends_with(b"%%EOF\n"));
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/Title (Report \\(draft\\))"));
        assert!(text.contains("/MediaBox [0 0 3.00 1.50]"), "4 x 2 pels at 96 dpi");
        assert!(text.contains("/Count 1"));
        // startxref points at "xref"; each entry at "N 0 obj". The tail
        // after the last stream is ASCII, read as bytes.
        let find = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).rposition(|w| w == needle);
        let tail_at = find(&pdf, b"startxref\n").unwrap() + b"startxref\n".len();
        let tail = std::str::from_utf8(&pdf[tail_at..]).unwrap();
        let start: usize = tail.lines().next().unwrap().parse().unwrap();
        assert!(pdf[start..].starts_with(b"xref\n0 7\n"));
        let table = std::str::from_utf8(&pdf[start..tail_at]).unwrap();
        let entries: Vec<usize> = table.lines().skip(3).take(6).map(|l| l[..10].parse().unwrap()).collect();
        for (i, at) in entries.iter().enumerate() {
            assert!(pdf[*at..].starts_with(format!("{} 0 obj", i + 1).as_bytes()), "object {}", i + 1);
        }
        // The image's stream inflates back to the pels.
        let image_at = entries[5];
        let body = &pdf[image_at..];
        let s = body.windows(7).position(|w| w == b"stream\n").unwrap() + 7;
        let e = body.windows(10).position(|w| w == b"\nendstream").unwrap();
        assert_eq!(miniz_oxide::inflate::decompress_to_vec_zlib(&body[s..e]).unwrap(), rgb);
    }

    #[test]
    fn titles_keep_to_printable_ascii() {
        assert_eq!(literal("a\\b\u{e9}"), "(a\\\\b?)");
        let pdf = document("", &[], 96);
        assert!(String::from_utf8_lossy(&pdf).contains("/Count 0"));
    }
}
