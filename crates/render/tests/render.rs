use mecofax_render::*;
use mecofax_t4::{Bitmap, Resolution};
use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str};
use std::io::Cursor;
use std::path::PathBuf;

const RESOLUTIONS: [Resolution; 3] = [
    Resolution::Standard,
    Resolution::Fine,
    Resolution::SuperFine,
];

fn samples_dir() -> PathBuf {
    let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/render-samples");
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn save_preview(name: &str, page: &Bitmap, width: u32) {
    std::fs::write(samples_dir().join(name), preview_png(page, width)).unwrap();
}

/// Fraction of black pixels in a rectangle given in millimetres from the top-left corner.
fn black_mm(page: &Bitmap, x0: f32, y0: f32, x1: f32, y1: f32) -> f64 {
    let px = |mm: f32| (mm / 25.4 * page.resolution.dpi_x()).round() as u32;
    let py = |mm: f32| (mm / 25.4 * page.resolution.dpi_y()).round() as u32;
    let (a, b) = (px(x0).min(page.width), px(x1).min(page.width));
    let (c, d) = (py(y0).min(page.height), py(y1).min(page.height));
    let mut n = 0u64;
    for y in c..d {
        for x in a..b {
            n += page.get(x, y) as u64;
        }
    }
    n as f64 / ((b - a) as f64 * (d - c) as f64).max(1.0)
}

fn black_total(page: &Bitmap) -> u64 {
    page.data.iter().map(|b| b.count_ones() as u64).sum()
}

/// Bounding box of black pixels (x0, y0, x1, y1) in pixels.
fn bbox(page: &Bitmap) -> Option<(u32, u32, u32, u32)> {
    let mut r: Option<(u32, u32, u32, u32)> = None;
    for y in 0..page.height {
        for x in 0..page.width {
            if page.get(x, y) {
                r = Some(match r {
                    None => (x, y, x + 1, y + 1),
                    Some((a, b, c, d)) => (a.min(x), b.min(y), c.max(x + 1), d.max(y + 1)),
                });
            }
        }
    }
    r
}

// ---------------------------------------------------------------------------------------
// Test documents

/// A4 PDF: title text in Helvetica at the top, a thick rule, a black box in the lower
/// right quadrant and a gray gradient image in the lower left. `landscape` swaps the
/// media box; `rotate` sets /Rotate on the second page.
fn test_pdf(pages: usize, landscape: bool, rotate: i32) -> Vec<u8> {
    let mut pdf = Pdf::new();
    let catalog = Ref::new(1);
    let tree = Ref::new(2);
    let font = Ref::new(3);
    let image = Ref::new(4);
    pdf.catalog(catalog).pages(tree);
    let page_ids: Vec<Ref> = (0..pages).map(|i| Ref::new(10 + i as i32 * 2)).collect();
    pdf.pages(tree)
        .kids(page_ids.iter().copied())
        .count(pages as i32);
    pdf.type1_font(font).base_font(Name(b"Helvetica"));
    let (w, h) = if landscape {
        (842.0, 595.0)
    } else {
        (595.0, 842.0)
    };
    // 64x64 gradient image.
    let pixels: Vec<u8> = (0..64 * 64).map(|i| ((i % 64) * 4) as u8).collect();
    let mut img = pdf.image_xobject(image, &pixels);
    img.width(64).height(64).bits_per_component(8);
    img.color_space().device_gray();
    img.finish();
    for (i, &id) in page_ids.iter().enumerate() {
        let content_id = Ref::new(id.get() + 1);
        let mut c = Content::new();
        c.begin_text();
        c.set_font(Name(b"F1"), 24.0);
        c.next_line(56.0, h - 80.0);
        c.show(Str(b"Hello Fax - Page"));
        c.end_text();
        c.set_line_width(3.0);
        c.move_to(56.0, h - 100.0);
        c.line_to(w - 56.0, h - 100.0);
        c.stroke();
        // Box in the lower right quadrant.
        c.rect(w * 0.6, h * 0.1, w * 0.25, h * 0.2);
        c.fill_nonzero();
        // Gradient image in the lower left quadrant.
        c.save_state();
        c.transform([w * 0.3, 0.0, 0.0, h * 0.2, w * 0.1, h * 0.1]);
        c.x_object(Name(b"Im1"));
        c.restore_state();
        let data = c.finish();
        pdf.stream(content_id, &data);
        let mut page = pdf.page(id);
        page.media_box(Rect::new(0.0, 0.0, w, h))
            .parent(tree)
            .contents(content_id);
        if i == 1 && rotate != 0 {
            page.rotate(rotate);
        }
        let mut res = page.resources();
        res.fonts().pair(Name(b"F1"), font);
        res.x_objects().pair(Name(b"Im1"), image);
        res.finish();
        page.finish();
    }
    pdf.finish()
}

/// Assemble a PDF from object bodies (1-based ids) with a correct xref table.
fn raw_pdf(objects: &[&str], trailer_extra: &str) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", i + 1, body).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R {trailer_extra} >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn encrypted_pdf() -> Vec<u8> {
    let hex32 = "6E".repeat(32);
    let o = "A1".repeat(32);
    raw_pdf(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R >>",
            "<< /Length 10 >>\nstream\n(encrypted)\nendstream",
            &format!("<< /Filter /Standard /V 1 /R 2 /O <{o}> /U <{hex32}> /P -44 >>"),
        ],
        "/Encrypt 5 0 R /ID [<0123456789ABCDEF0123456789ABCDEF> <0123456789ABCDEF0123456789ABCDEF>]",
    )
}

fn png_bytes(img: &image::DynamicImage) -> Vec<u8> {
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

/// Black square in the middle of a white image.
fn square_image(w: u32, h: u32) -> image::GrayImage {
    image::GrayImage::from_fn(w, h, |x, y| {
        let inside = x >= w / 4 && x < w * 3 / 4 && y >= h / 4 && y < h * 3 / 4;
        image::Luma([if inside { 0 } else { 255 }])
    })
}

fn jpeg_with_density(img: &image::GrayImage, dpi: u16) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95);
    enc.set_pixel_density(image::codecs::jpeg::PixelDensity::dpi(dpi));
    enc.encode_image(img).unwrap();
    out
}

/// Insert an EXIF APP1 segment with the given orientation after SOI.
fn with_exif_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
    let mut tiff = b"II*\0\x08\0\0\0".to_vec();
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&0x0112u16.to_le_bytes());
    tiff.extend_from_slice(&3u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&(orientation as u32).to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());
    let mut seg = b"Exif\0\0".to_vec();
    seg.extend_from_slice(&tiff);
    let mut out = jpeg[..2].to_vec();
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&((seg.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&seg);
    out.extend_from_slice(&jpeg[2..]);
    out
}

fn sample_text() -> String {
    let mut s = String::from(
        "MecoFax Testdokument\n====================\n\nGrüße aus München! Äpfel, Öl, Übermut, Straße – ß.\n\
         Tab:\tA\tB\tC\nLatin Extended-A: ĀāĂăĄąĆćČčĎďĒēĘęĚěĞğĪīİıŁłŃńŇňŌōŐőŒœŘřŚśŠšŤťŪūŮůŰűŸŹźŻżŽž\n\n",
    );
    for i in 1..=30 {
        s.push_str(&format!(
            "{i:3}. Dies ist eine längere Zeile, die automatisch umbrochen werden muss, weil sie deutlich mehr als achtzig Zeichen enthält.\n"
        ));
    }
    s.push('\u{0C}');
    s.push_str("Seite nach Seitenvorschub (form feed).\n");
    s
}

fn test_cover(lang: &str, logo: bool) -> CoverPage {
    let de = lang == "de";
    CoverPage {
        language: lang.into(),
        to_name: "Dr. Erika Mustermann".into(),
        to_company: "Musterfirma GmbH & Co. KG".into(),
        to_number: "+49 30 1234567".into(),
        from_name: "Jörg Müller".into(),
        from_company: "MecoFax Büroservice".into(),
        from_number: "+49 89 7654321".into(),
        from_email: "joerg.mueller@example.com".into(),
        subject: if de {
            "Angebot Nr. 2026-117 – Wartungsvertrag Faxserver".into()
        } else {
            "Quote no. 2026-117 – fax server maintenance".into()
        },
        message: if de {
            "Sehr geehrte Frau Dr. Mustermann,\n\nanbei erhalten Sie wie besprochen unser Angebot für den Wartungsvertrag. \
             Die Konditionen gelten bis zum 31.12.2026. Für Rückfragen stehe ich Ihnen gerne zur Verfügung.\n\n\
             Mit freundlichen Grüßen\nJörg Müller"
                .into()
        } else {
            "Dear Dr. Mustermann,\n\nas discussed, please find enclosed our quote for the maintenance contract. \
             The terms are valid until 31 December 2026. Please do not hesitate to contact me with any questions.\n\n\
             Kind regards\nJörg Müller"
                .into()
        },
        date: if de {
            "30.11.2026 14:05".into()
        } else {
            "2026-11-30 14:05".into()
        },
        total_pages: 3,
        logo: logo.then(test_logo),
    }
}

/// A simple logo: a dark ring and a bar, as PNG with alpha.
fn test_logo() -> Vec<u8> {
    let img = image::RgbaImage::from_fn(400, 160, |x, y| {
        let (cx, cy) = (80.0, 80.0);
        let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
        if (45.0..70.0).contains(&d) || (x > 170 && x < 390 && (60..100).contains(&y)) {
            image::Rgba([20, 40, 120, 255])
        } else {
            image::Rgba([0, 0, 0, 0])
        }
    });
    png_bytes(&image::DynamicImage::ImageRgba8(img))
}

// ---------------------------------------------------------------------------------------
// Detection and errors

#[test]
fn detection_and_errors() {
    assert!(matches!(
        SourceDocument::load(vec![], None),
        Err(RenderError::Empty)
    ));
    assert!(matches!(
        SourceDocument::load(b"  \n ".to_vec(), Some("a.txt")),
        Err(RenderError::Empty)
    ));
    let binary: Vec<u8> = (0..2000u32).map(|i| (i * 7919 % 256) as u8).collect();
    assert!(matches!(
        SourceDocument::load(binary.clone(), Some("x.bin")),
        Err(RenderError::Unsupported)
    ));
    assert!(matches!(
        SourceDocument::load(binary, Some("x.png")),
        Err(RenderError::Invalid(_))
    ));
    assert!(matches!(
        SourceDocument::load(b"%PDF-1.7\ngarbage".to_vec(), None),
        Err(RenderError::Invalid(_))
    ));
    assert!(matches!(
        SourceDocument::load(encrypted_pdf(), Some("x.pdf")),
        Err(RenderError::Encrypted)
    ));
    // Filename is only a hint: a PNG called .pdf is an image, text called .png is text.
    let png = png_bytes(&image::DynamicImage::ImageLuma8(square_image(50, 50)));
    assert_eq!(
        SourceDocument::load(png, Some("doc.pdf")).unwrap().kind,
        SourceKind::Image
    );
    assert_eq!(
        SourceDocument::load(b"hello".to_vec(), Some("x.png"))
            .unwrap()
            .kind,
        SourceKind::Text
    );
    // Latin-1 text with a .txt name.
    let latin1 = b"Gr\xfc\xdfe aus K\xf6ln".to_vec();
    let d = SourceDocument::load(latin1, Some("brief.TXT")).unwrap();
    assert_eq!(d.kind, SourceKind::Text);
    // Page index out of range.
    assert!(d.rasterize(5, &RasterOptions::default()).is_err());
}

// ---------------------------------------------------------------------------------------
// PDF

#[test]
fn pdf_rasterization_all_resolutions() {
    let doc = SourceDocument::load(test_pdf(3, false, 0), Some("t.pdf")).unwrap();
    assert_eq!(doc.kind, SourceKind::Pdf);
    assert_eq!(doc.page_count(), 3);
    for res in RESOLUTIONS {
        let opts = RasterOptions {
            resolution: res,
            ..Default::default()
        };
        let pages = doc.rasterize(0, &opts).unwrap();
        assert_eq!(pages.len(), 1);
        let p = &pages[0];
        assert_eq!((p.width, p.height), (1728, page_height(res)));
        // Box: x 60%..85%, y (from top) 70%..90% of 297 mm (page is ~1.7% smaller and
        // shifted by the header band).
        let bx = black_mm(p, 0.62 * 215.0, 0.72 * 297.0, 0.82 * 215.0, 0.88 * 297.0);
        assert!(bx > 0.97, "{res:?} box {bx}");
        // Title area has text, the area right of it is empty.
        let title = black_mm(p, 18.0, 20.0, 110.0, 32.0);
        assert!(title > 0.04 && title < 0.6, "{res:?} title {title}");
        assert!(black_mm(p, 140.0, 15.0, 200.0, 30.0) < 0.001);
        // Middle of the page is empty.
        assert!(black_mm(p, 20.0, 60.0, 190.0, 180.0) < 0.001);
        // Header band is kept free.
        assert!(black_mm(p, 0.0, 0.0, 215.0, 5.0) == 0.0);
        save_preview(&format!("pdf-{res:?}.png"), p, 600);
        if res == Resolution::Fine {
            // Gradient image: thresholded at 160 -> left part black, right part white.
            assert!(black_mm(p, 25.0, 0.72 * 297.0, 35.0, 0.88 * 297.0) > 0.95);
            assert!(black_mm(p, 75.0, 0.72 * 297.0, 85.0, 0.88 * 297.0) < 0.05);
            // Floyd–Steinberg makes the gradient gray: mixed pixels across the image.
            let fs = doc
                .rasterize(
                    0,
                    &RasterOptions {
                        dither: Dither::FloydSteinberg,
                        ..opts
                    },
                )
                .unwrap();
            let mid = black_mm(&fs[0], 45.0, 0.72 * 297.0, 55.0, 0.88 * 297.0);
            assert!(mid > 0.3 && mid < 0.8, "FS mid {mid}");
            let ord = doc
                .rasterize(
                    0,
                    &RasterOptions {
                        dither: Dither::Ordered,
                        ..opts
                    },
                )
                .unwrap();
            let mid = black_mm(&ord[0], 45.0, 0.72 * 297.0, 55.0, 0.88 * 297.0);
            assert!(mid > 0.3 && mid < 0.8, "ordered mid {mid}");
            save_preview("pdf-Fine-floyd-steinberg.png", &fs[0], 600);
        }
    }
}

#[test]
fn pdf_landscape_and_rotate() {
    // Landscape page: auto-rotated counter-clockwise, so the box (lower right in the
    // landscape page) ends up in the lower left... of the rotated portrait page: the
    // landscape right edge becomes the top.
    let doc = SourceDocument::load(test_pdf(2, true, 90), None).unwrap();
    let p = &doc.rasterize(0, &RasterOptions::default()).unwrap()[0];
    let b = bbox(p).unwrap();
    assert!(
        b.3 - b.1 > b.2 - b.0,
        "rotated content is taller than wide: {b:?}"
    );
    save_preview("pdf-landscape-autorotate.png", p, 400);
    // Without auto-rotation the landscape page is scaled to the width (letterboxed).
    let p2 = &doc
        .rasterize(
            0,
            &RasterOptions {
                auto_rotate: false,
                ..Default::default()
            },
        )
        .unwrap()[0];
    save_preview("pdf-landscape-no-autorotate.png", p2, 400);
    let b2 = bbox(p2).unwrap();
    assert!(b2.2 - b2.0 > 1300 && (b2.3 - b2.1) < 1700, "{b2:?}");
    // Page 2 has /Rotate 90 on a landscape media box -> portrait; no auto-rotation needed.
    let p3 = &doc.rasterize(1, &RasterOptions::default()).unwrap()[0];
    let b3 = bbox(p3).unwrap();
    assert!(b3.3 - b3.1 > 1800 && b3.3 - b3.1 > b3.2 - b3.0, "{b3:?}");
    // Explicit rotation by 180 degrees moves the title to the bottom.
    let portrait = SourceDocument::load(test_pdf(1, false, 0), None).unwrap();
    let r = &portrait
        .rasterize(
            0,
            &RasterOptions {
                rotation: Rotation::R180,
                ..Default::default()
            },
        )
        .unwrap()[0];
    assert!(black_mm(r, 100.0, 265.0, 197.0, 280.0) > 0.04);
    assert!(black_mm(r, 18.0, 20.0, 110.0, 32.0) < 0.01);
}

#[test]
fn pdf_fit_modes() {
    // A small page (A6) with a full-page box.
    let mut pdf = Pdf::new();
    pdf.catalog(Ref::new(1)).pages(Ref::new(2));
    pdf.pages(Ref::new(2)).kids([Ref::new(3)]).count(1);
    let mut c = Content::new();
    c.rect(0.0, 0.0, 298.0, 420.0);
    c.fill_nonzero();
    let data = c.finish();
    pdf.stream(Ref::new(4), &data);
    pdf.page(Ref::new(3))
        .media_box(Rect::new(0.0, 0.0, 298.0, 420.0))
        .parent(Ref::new(2))
        .contents(Ref::new(4));
    let doc = SourceDocument::load(pdf.finish(), None).unwrap();
    let actual = &doc
        .rasterize(
            0,
            &RasterOptions {
                fit: Fit::Actual,
                ..Default::default()
            },
        )
        .unwrap()[0];
    let b = bbox(actual).unwrap();
    // 298 pt = 105.1 mm = 844 px at 204 dpi.
    assert!((b.2 - b.0).abs_diff(844) <= 2, "{b:?}");
    let contain = &doc.rasterize(0, &RasterOptions::default()).unwrap()[0];
    let b = bbox(contain).unwrap();
    assert!(b.3 - b.1 > 2200, "{b:?}");
    let width = &doc
        .rasterize(
            0,
            &RasterOptions {
                fit: Fit::Width,
                ..Default::default()
            },
        )
        .unwrap();
    // Scaled to 1728 px width the A6 page is taller than A4: split in two.
    assert_eq!(width.len(), 2);
}

// ---------------------------------------------------------------------------------------
// Images

#[test]
fn png_jpeg_and_dpi() {
    // 600x600 at 300 dpi = 2 inch -> 408 px wide at 204 dpi with Fit::Actual; the black
    // square is half of it.
    let img = square_image(600, 600);
    let jpeg = jpeg_with_density(&img, 300);
    let doc = SourceDocument::load(jpeg, Some("scan.jpg")).unwrap();
    assert_eq!(doc.kind, SourceKind::Image);
    let p = &doc
        .rasterize(
            0,
            &RasterOptions {
                fit: Fit::Actual,
                ..Default::default()
            },
        )
        .unwrap()[0];
    let b = bbox(p).unwrap();
    assert!((b.2 - b.0).abs_diff(204) <= 3, "{b:?}");
    // Centered.
    assert!(((b.0 + b.2) / 2).abs_diff(864) <= 3);
    // Without DPI metadata (PNG): 200 dpi default -> 600 px = 3 in = 612 px; square 306.
    let png = png_bytes(&image::DynamicImage::ImageLuma8(img));
    let doc = SourceDocument::load(png, None).unwrap();
    for res in RESOLUTIONS {
        let p = &doc
            .rasterize(
                0,
                &RasterOptions {
                    fit: Fit::Actual,
                    resolution: res,
                    ..Default::default()
                },
            )
            .unwrap()[0];
        let b = bbox(p).unwrap();
        assert!((b.2 - b.0).abs_diff(306) <= 3, "{b:?}");
        // Square stays square physically.
        let h_in = (b.3 - b.1) as f32 / res.dpi_y();
        let w_in = (b.2 - b.0) as f32 / 204.0;
        assert!((h_in - w_in).abs() < 0.03, "{res:?} {w_in} {h_in}");
    }
    // Contain fills the page width (minus margins).
    let p = &doc.rasterize(0, &RasterOptions::default()).unwrap()[0];
    let b = bbox(p).unwrap();
    assert!((b.2 - b.0) > 750, "{b:?}");
}

#[test]
fn jpeg_exif_orientation() {
    // 200x100, black left half. EXIF orientation 6 = rotate 90° cw -> 100x200, black top.
    let img = image::GrayImage::from_fn(200, 100, |x, _| {
        image::Luma([if x < 100 { 0 } else { 255 }])
    });
    let jpeg = with_exif_orientation(&jpeg_with_density(&img, 100), 6);
    let doc = SourceDocument::load(jpeg, None).unwrap();
    let p = &doc
        .rasterize(
            0,
            &RasterOptions {
                auto_rotate: false,
                fit: Fit::Actual,
                ..Default::default()
            },
        )
        .unwrap()[0];
    let b = bbox(p).unwrap();
    // Black part: 100 px wide (1 in = 204 px) and 1 in tall.
    assert!((b.2 - b.0).abs_diff(204) <= 4, "{b:?}");
    assert!(((b.3 - b.1) as f32 / 195.58 - 1.0).abs() < 0.03, "{b:?}");
    // It is the upper half of the image, which is centred in the area below the header
    // band (5 mm = 38 rows): above the centre of that area.
    assert!(b.3 <= 38 + (2287 - 38) / 2 + 3, "{b:?}");
}

#[test]
fn gif_bmp_webp_decode() {
    let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(120, 80, |x, y| {
        image::Rgb(if (x / 20 + y / 20) % 2 == 0 {
            [0, 0, 0]
        } else {
            [255, 255, 255]
        })
    }));
    for fmt in [
        image::ImageFormat::Gif,
        image::ImageFormat::Bmp,
        image::ImageFormat::WebP,
        image::ImageFormat::Tiff,
    ] {
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), fmt).unwrap();
        let doc = SourceDocument::load(out, None).unwrap_or_else(|e| panic!("{fmt:?}: {e}"));
        assert_eq!(doc.kind, SourceKind::Image);
        let p = &doc.rasterize(0, &RasterOptions::default()).unwrap()[0];
        let f = black_total(p) as f64;
        assert!(f > 100_000.0, "{fmt:?}");
    }
}

#[test]
fn tall_image_is_split_with_fit_width() {
    // 1000 x 5000 px with text-like bars every 50 px.
    let img = image::GrayImage::from_fn(1000, 5000, |_, y| {
        image::Luma([if y % 50 < 20 { 0 } else { 255 }])
    });
    let doc = SourceDocument::load(png_bytes(&image::DynamicImage::ImageLuma8(img)), None).unwrap();
    let pages = doc
        .rasterize(
            0,
            &RasterOptions {
                fit: Fit::Width,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(pages.len() >= 3, "{}", pages.len());
    let contain = doc.rasterize(0, &RasterOptions::default()).unwrap();
    assert_eq!(contain.len(), 1);
}

#[test]
fn brightness_and_contrast() {
    let img = image::GrayImage::from_pixel(100, 100, image::Luma([140]));
    let doc = SourceDocument::load(png_bytes(&image::DynamicImage::ImageLuma8(img)), None).unwrap();
    let base = black_total(&doc.rasterize(0, &RasterOptions::default()).unwrap()[0]);
    let bright = black_total(
        &doc.rasterize(
            0,
            &RasterOptions {
                brightness: 40,
                ..Default::default()
            },
        )
        .unwrap()[0],
    );
    assert!(base > 1_000_000 && bright == 0, "{base} {bright}");
    let thr = black_total(
        &doc.rasterize(
            0,
            &RasterOptions {
                threshold: 100,
                ..Default::default()
            },
        )
        .unwrap()[0],
    );
    assert_eq!(thr, 0);
}

// ---------------------------------------------------------------------------------------
// TIFF

fn fax_test_page(res: Resolution, seed: u32) -> Bitmap {
    let mut b = Bitmap::new(1728, page_height(res), res);
    for y in 0..b.height {
        for x in 0..b.width {
            let v = (x / 40 + y / 30 + seed).is_multiple_of(7)
                || (x * 3 + y * 5 + seed).is_multiple_of(97);
            b.set(x, y, v);
        }
    }
    b
}

#[test]
fn tiff_write_and_read_back() {
    let pages = vec![
        fax_test_page(Resolution::Fine, 0),
        fax_test_page(Resolution::Fine, 3),
        fax_test_page(Resolution::Standard, 5),
    ];
    let tiff = pages_to_tiff(&pages);
    let back = tiff_to_pages(&tiff).unwrap();
    assert_eq!(back.len(), 3);
    for (a, b) in pages.iter().zip(&back) {
        assert_eq!(a, b);
    }
    // Independent check with the `tiff` crate.
    let mut dec = tiff::decoder::Decoder::new(Cursor::new(&tiff)).unwrap();
    for (i, p) in pages.iter().enumerate() {
        if i > 0 {
            dec.next_image().unwrap();
        }
        assert_eq!(dec.dimensions().unwrap(), (1728, p.height));
        let tags = [
            (tiff::tags::Tag::Compression, 4u32),
            (tiff::tags::Tag::PhotometricInterpretation, 0),
            (tiff::tags::Tag::FillOrder, 1),
            (tiff::tags::Tag::ResolutionUnit, 2),
        ];
        for (tag, v) in tags {
            assert_eq!(dec.get_tag_u32(tag).unwrap(), v, "{tag:?}");
        }
        let yres = dec.get_tag(tiff::tags::Tag::YResolution).unwrap();
        let expect = if p.resolution == Resolution::Fine {
            196
        } else {
            98
        };
        assert!(
            format!("{yres:?}").contains(&expect.to_string()),
            "{yres:?}"
        );
    }
    // As a source document: passthrough for fax pages.
    let doc = SourceDocument::load(tiff.clone(), Some("fax.tif")).unwrap();
    assert_eq!(doc.kind, SourceKind::Image);
    assert_eq!(doc.page_count(), 3);
    let p = doc.rasterize(1, &RasterOptions::default()).unwrap();
    assert_eq!(p[0], pages[1]);
    let std = doc.rasterize(2, &RasterOptions::default()).unwrap();
    let converted = pages[2].convert_resolution(Resolution::Fine);
    assert_eq!(std[0].height, 2287);
    assert_eq!(std[0].data[..converted.data.len()], converted.data[..]);
}

/// Build a single-page G3 (MH, FillOrder=2) TIFF by hand.
fn g3_tiff(page: &Bitmap, t4_2d: bool) -> Vec<u8> {
    let data = mecofax_t4::encode(
        page,
        &mecofax_t4::EncodeOptions {
            compression: if t4_2d {
                mecofax_t4::Compression::MR
            } else {
                mecofax_t4::Compression::MH
            },
            min_bits_per_row: 0,
            end_of_page: false,
        },
    );
    let mut out = b"II*\0".to_vec();
    out.extend_from_slice(&8u32.to_le_bytes());
    let entries: [(u16, u16, u32, u32); 11] = [
        (256, 4, 1, page.width),
        (257, 4, 1, page.height),
        (258, 3, 1, 1),
        (259, 3, 1, 3),
        (262, 3, 1, 0),
        (266, 3, 1, 2),
        (273, 4, 1, 0), // patched
        (278, 4, 1, page.height),
        (279, 4, 1, data.len() as u32),
        (292, 4, 1, t4_2d as u32),
        (296, 3, 1, 2),
    ];
    let ifd_len = 2 + entries.len() * 12 + 4;
    let data_off = 8 + ifd_len as u32;
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for (tag, typ, count, mut value) in entries {
        if tag == 273 {
            value = data_off;
        }
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&typ.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&data);
    out
}

#[test]
fn g3_tiff_input() {
    let page = fax_test_page(Resolution::Fine, 1);
    for two_d in [false, true] {
        let tiff = g3_tiff(&page, two_d);
        let back = tiff_to_pages(&tiff).unwrap();
        // No resolution tags: assumed fine.
        assert_eq!(back[0].data, page.data, "2d={two_d}");
    }
}

#[test]
fn multipage_gray_tiff() {
    let mut out = Cursor::new(Vec::new());
    {
        let mut enc = tiff::encoder::TiffEncoder::new(&mut out).unwrap();
        for i in 0..3u8 {
            let data: Vec<u8> = (0..200 * 300)
                .map(|p| if (p / 200) % 60 < 30 { 20 * i } else { 255 })
                .collect();
            enc.write_image::<tiff::encoder::colortype::Gray8>(200, 300, &data)
                .unwrap();
        }
    }
    let doc = SourceDocument::load(out.into_inner(), None).unwrap();
    assert_eq!(doc.page_count(), 3);
    for i in 0..3 {
        let p = doc.rasterize(i, &RasterOptions::default()).unwrap();
        assert!(black_total(&p[0]) > 10_000);
    }
}

// ---------------------------------------------------------------------------------------
// Text

#[test]
fn text_documents() {
    let doc = SourceDocument::load(sample_text().into_bytes(), Some("brief.txt")).unwrap();
    assert_eq!(doc.kind, SourceKind::Text);
    // 6 heading lines + 30 lines wrapped to two lines each > one page, then a form feed.
    assert_eq!(doc.page_count(), 3);
    for res in RESOLUTIONS {
        let opts = RasterOptions {
            resolution: res,
            ..Default::default()
        };
        let p = &doc.rasterize(0, &opts).unwrap()[0];
        assert_eq!(p.height, page_height(res));
        let b = bbox(p).unwrap();
        // Left margin ~22.5 mm (20 mm + centering of A4 on the 215 mm fax width).
        let left_mm = b.0 as f32 / 204.0 * 25.4;
        assert!((20.0..25.0).contains(&left_mm), "{left_mm}");
        let top_mm = b.1 as f32 / res.dpi_y() * 25.4;
        assert!((15.0..20.0).contains(&top_mm), "{top_mm}");
        // Right edge within the 80-column area.
        let right_mm = b.2 as f32 / 204.0 * 25.4;
        assert!(right_mm < 195.0, "{right_mm}");
        // Text density is plausible.
        let ink = black_mm(p, 22.0, 20.0, 190.0, 200.0);
        assert!(ink > 0.03 && ink < 0.3, "{ink}");
        save_preview(&format!("text-{res:?}.png"), p, 1000);
        // Full-resolution sample for close inspection.
        if res != Resolution::SuperFine {
            std::fs::write(
                samples_dir().join(format!("text-{res:?}-full.png")),
                preview_png(p, 1728),
            )
            .unwrap();
        }
    }
    let second = &doc.rasterize(1, &RasterOptions::default()).unwrap()[0];
    assert!(black_total(second) > 1000);
}

// ---------------------------------------------------------------------------------------
// Header line and cover page

#[test]
fn header_line() {
    let header = HeaderLine {
        left: "30.11.2026 14:05  MecoFax Büro  +49 30 1234567".into(),
        center: "Angebot Nr. 2026-117".into(),
        right: "Seite 1/3".into(),
    };
    for res in RESOLUTIONS {
        let mut page = Bitmap::new(1728, page_height(res), res);
        // Content reaching into the band is cleared.
        page.data.fill(0xFF);
        draw_header(&mut page, &header);
        let band_rows = (5.0 / 25.4 * res.dpi_y()).round() as u32;
        assert!(page.get(10, band_rows + 1), "below the band is untouched");
        let mut band = Bitmap::new(1728, band_rows, res);
        band.data
            .copy_from_slice(&page.data[..band_rows as usize * page.stride()]);
        let b = bbox(&band).unwrap();
        let top_mm = b.1 as f32 / res.dpi_y() * 25.4;
        let bottom_mm = b.3 as f32 / res.dpi_y() * 25.4;
        assert!(
            top_mm > 1.0 && bottom_mm < 5.0,
            "{res:?}: {top_mm}..{bottom_mm}"
        );
        // Left, centre and right parts.
        assert!(black_mm(&page, 6.0, 1.0, 60.0, 5.0) > 0.05);
        assert!(black_mm(&page, 95.0, 1.0, 120.0, 5.0) > 0.05);
        assert!(black_mm(&page, 190.0, 1.0, 208.0, 5.0) > 0.05);
        let mut white = Bitmap::new(1728, page_height(res), res);
        draw_header(&mut white, &header);
        // Crop of the top band, at full resolution, for visual inspection.
        let crop_rows = (12.0 / 25.4 * res.dpi_y()) as u32;
        let mut crop = Bitmap::new(1728, crop_rows, res);
        crop.data
            .copy_from_slice(&white.data[..crop_rows as usize * white.stride()]);
        save_preview(&format!("header-{res:?}.png"), &crop, 1728);
    }
    // Over-long parts are shortened instead of overlapping.
    let long = HeaderLine {
        left: "L".repeat(120),
        center: "C".repeat(120),
        right: "Seite 12/34".into(),
    };
    let mut page = Bitmap::new(1728, 2287, Resolution::Fine);
    draw_header(&mut page, &long);
    assert!(black_mm(&page, 195.0, 1.0, 208.0, 5.0) > 0.05);
}

#[test]
fn cover_pages() {
    for lang in ["de", "en"] {
        for res in RESOLUTIONS {
            let cover = test_cover(lang, true);
            let page = render_cover_page(&cover, res);
            assert_eq!((page.width, page.height), (1728, page_height(res)));
            // Title top left, logo top right, rule below.
            assert!(
                black_mm(&page, 22.0, 20.0, 60.0, 31.0) > 0.15,
                "{lang} {res:?} title"
            );
            assert!(
                black_mm(&page, 140.0, 16.0, 195.0, 32.0) > 0.05,
                "{lang} {res:?} logo"
            );
            // The page is not grayish: overall ink is modest.
            let ink = black_total(&page) as f64 / (1728.0 * page.height as f64);
            assert!(ink > 0.01 && ink < 0.08, "{ink}");
            // Nothing in the header band.
            assert_eq!(black_mm(&page, 0.0, 0.0, 215.0, 5.0), 0.0);
            save_preview(&format!("cover-{lang}-{res:?}.png"), &page, 1000);
            if res == Resolution::Standard {
                std::fs::write(
                    samples_dir().join(format!("cover-{lang}-Standard-full.png")),
                    preview_png(&page, 1728),
                )
                .unwrap();
            }
        }
    }
    // Minimal cover and an over-long message do not panic and stay within the page.
    let minimal = CoverPage {
        language: "de".into(),
        ..Default::default()
    };
    let p = render_cover_page(&minimal, Resolution::Fine);
    assert!(black_total(&p) > 1000);
    let long = CoverPage {
        message: "Lorem ipsum dolor sit amet. ".repeat(400),
        ..test_cover("en", false)
    };
    let p = render_cover_page(&long, Resolution::Fine);
    // The footer area stays readable (message truncated before it).
    assert!(black_mm(&p, 22.0, 279.0, 190.0, 290.0) < 0.2);
}

// ---------------------------------------------------------------------------------------
// Previews and PDF output

#[test]
fn previews() {
    for res in RESOLUTIONS {
        let page = fax_test_page(res, 2);
        let t = std::time::Instant::now();
        let png = preview_png(&page, 300);
        let el = t.elapsed();
        let img = image::load_from_memory(&png).unwrap();
        assert_eq!(img.width(), 300);
        // 1728 px @ 204 dpi = 215.15 mm wide, 297 mm tall.
        let expect =
            (300.0f32 * (page.height as f32 / res.dpi_y()) / (1728.0 / 204.0)).round() as u32;
        assert_eq!(img.height(), expect, "{res:?}");
        assert!((img.height() as f32 / 300.0 - 297.0 / 215.15).abs() < 0.01);
        println!("preview {res:?}: {el:?}");
        if res == Resolution::Fine {
            assert!(el.as_millis() < 60, "preview took {el:?}");
        }
        // Gray levels: the test pattern averages to a mid gray, not pure black/white.
        let g = img.to_luma8();
        assert!(g.pixels().any(|p| p.0[0] > 20 && p.0[0] < 235));
    }
}

#[test]
fn pdf_output_round_trip() {
    let pages = vec![
        render_cover_page(&test_cover("de", true), Resolution::Fine),
        fax_test_page(Resolution::Standard, 1),
        fax_test_page(Resolution::SuperFine, 4),
    ];
    let meta = PdfMeta {
        title: "Fax an Musterfirma".into(),
        author: "Jörg Müller".into(),
        subject: "Angebot".into(),
    };
    let pdf = pages_to_pdf(&pages, &meta);
    std::fs::write(samples_dir().join("output.pdf"), &pdf).unwrap();
    assert!(pdf.windows(14).any(|w| w == b"CCITTFaxDecode"));
    // Render back with hayro at the pages' own resolution and compare pixels.
    let doc = hayro::hayro_syntax::Pdf::new(std::sync::Arc::new(pdf.clone())).unwrap();
    assert_eq!(doc.pages().len(), 3);
    for (page, original) in doc.pages().iter().zip(&pages) {
        let (w, h) = page.render_dimensions();
        // A4 at 100 % zoom: 215.15 x 297 mm.
        assert!((w - 609.9).abs() < 1.0, "{w}");
        assert!((h - 841.9).abs() < 1.5, "{h}");
        let sx = original.width as f32 / w;
        let sy = original.height as f32 / h;
        let pix = hayro::render(
            page,
            &hayro::RenderCache::new(),
            &Default::default(),
            &hayro::RenderSettings::default(),
            &hayro::PixmapSettings {
                x_scale: sx,
                y_scale: sy,
                bg_color: hayro::vello_cpu::color::palette::css::WHITE,
            },
        );
        let rgba = pix.data_as_u8_slice();
        let (pw, ph) = (pix.width() as u32, pix.height() as u32);
        let mut diff = 0u64;
        let mut n = 0u64;
        for y in 0..ph.min(original.height) {
            for x in 0..pw.min(original.width) {
                let black = rgba[((y * pw + x) * 4) as usize] < 128;
                diff += (black != original.get(x, y)) as u64;
                n += 1;
            }
        }
        let frac = diff as f64 / n as f64;
        assert!(frac < 0.01, "{frac}");
    }
    // The document info is present.
    let s = String::from_utf8_lossy(&pdf);
    assert!(s.contains("/Producer"));
    // As input again: the PDF loads as a fax document.
    let again = SourceDocument::load(pdf, Some("x.pdf")).unwrap();
    assert_eq!(again.page_count(), 3);
    let p = &again.rasterize(0, &RasterOptions::default()).unwrap()[0];
    save_preview("pdf-roundtrip-cover.png", p, 600);
}

#[test]
fn rasterize_performance() {
    let doc = SourceDocument::load(test_pdf(1, false, 0), None).unwrap();
    let t = std::time::Instant::now();
    let _ = doc.rasterize(0, &RasterOptions::default()).unwrap();
    println!("PDF page at fine: {:?}", t.elapsed());
    let doc = SourceDocument::load(sample_text().into_bytes(), None).unwrap();
    let t = std::time::Instant::now();
    let _ = doc.rasterize(0, &RasterOptions::default()).unwrap();
    println!("text page at fine: {:?}", t.elapsed());
    let t = std::time::Instant::now();
    let _ = render_cover_page(&test_cover("de", true), Resolution::Fine);
    println!("cover page at fine: {:?}", t.elapsed());
}
