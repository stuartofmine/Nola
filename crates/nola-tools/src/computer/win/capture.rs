// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
use windows::{
    Graphics::Imaging::*, Media::Ocr::OcrEngine, Storage::Streams::DataWriter,
    Win32::Graphics::Gdi::*,
};

fn monitors() -> R<Vec<RECT>> {
    unsafe extern "system" fn visit(h: HMONITOR, _: HDC, _: *mut RECT, p: LPARAM) -> BOOL {
        let list = &mut *(p.0 as *mut Vec<RECT>);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(h, &mut info).as_bool() {
            if info.dwFlags & 1 != 0 {
                list.insert(0, info.rcMonitor)
            } else {
                list.push(info.rcMonitor)
            }
        }
        TRUE
    }
    let mut list = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(visit),
            LPARAM(&mut list as *mut _ as isize),
        )
        .ok()
        .map_err(|_| "capture")?
    }
    Ok(list)
}
pub fn displays() -> R<Value> {
    let list = monitors()?
        .into_iter()
        .enumerate()
        .map(|(i, r)| json!({"display_index":i+1,"display_id":i+1,"is_main":i==0,"bounds":rect(r)}))
        .collect::<Vec<_>>();
    Ok(json!({"displays":list}))
}
pub fn default_area(a: &Value) -> R<RECT> {
    if a.get("display_index").is_some() && a.get("display_id").is_some() {
        return Err("invalid");
    }
    let index = bounded(a, "display_index", bounded(a, "display_id", 1, 128)?, 128)?;
    monitors()?
        .get(index.wrapping_sub(1) as usize)
        .copied()
        .ok_or("invalid")
}
pub fn region(a: &Value) -> R<RECT> {
    let POINT { x, y } = point(a)?;
    let (w, h) = (number(a, "width")?, number(a, "height")?);
    if w <= 0 || h <= 0 {
        return Err("invalid");
    }
    Ok(RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    })
}
pub fn area(a: &Value) -> R<RECT> {
    if a.get("region").is_some() {
        region(&a["region"])
    } else if ["x", "y", "width", "height"]
        .iter()
        .any(|k| a.get(k).is_some())
    {
        region(a)
    } else {
        default_area(a)
    }
}
fn pixels(r: RECT) -> R<(i32, i32, Vec<u8>)> {
    let (w, h) = (
        r.right.saturating_sub(r.left),
        r.bottom.saturating_sub(r.top),
    );
    if w <= 0
        || h <= 0
        || w as i64 * h as i64 > 36_000_000
        || !monitors()?
            .iter()
            .any(|m| r.right > m.left && r.left < m.right && r.bottom > m.top && r.top < m.bottom)
    {
        return Err("invalid");
    }
    let mut data = vec![0u8; (w * h * 4) as usize];
    unsafe {
        let dc = GetDC(None);
        if dc.is_invalid() {
            return Err("capture");
        }
        let mem = CreateCompatibleDC(Some(dc));
        let bitmap = CreateCompatibleBitmap(dc, w, h);
        let ok = if mem.is_invalid() || bitmap.is_invalid() {
            false
        } else {
            let prev = SelectObject(mem, bitmap.into());
            let copied = BitBlt(
                mem,
                0,
                0,
                w,
                h,
                Some(dc),
                r.left,
                r.top,
                SRCCOPY | CAPTUREBLT,
            );
            SelectObject(mem, prev);
            let mut info = BITMAPINFO::default();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            };
            copied.is_ok()
                && GetDIBits(
                    mem,
                    bitmap,
                    0,
                    h as u32,
                    Some(data.as_mut_ptr().cast()),
                    &mut info,
                    DIB_RGB_COLORS,
                ) == h
        };
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, dc);
        if !ok {
            return Err("capture");
        }
    }
    for px in data.chunks_exact_mut(4) {
        px[3] = 255;
    }
    Ok((w, h, data))
}
pub fn shot(r: RECT, dir: &Path) -> R<Value> {
    let (w, h, mut data) = pixels(r)?;
    for px in data.chunks_exact_mut(4) {
        px.swap(0, 2)
    }
    let path = dir.join("desktop.png");
    let mut file = std::fs::File::create_new(&path).map_err(|_| "capture")?;
    image::write_buffer_with_format(
        &mut file,
        &data,
        w as u32,
        h as u32,
        image::ExtendedColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .map_err(|_| "capture")?;
    Ok(
        json!({"screenshot_path":path,"logical_width":w,"logical_height":h,"origin_x":r.left,"origin_y":r.top}),
    )
}
pub fn ocr(a: &Value) -> R<Vec<Value>> {
    let r = area(a)?;
    let (w, h, pixels) = pixels(r)?;
    let read = || -> windows::core::Result<Vec<Value>> {
        let writer = DataWriter::new()?;
        writer.WriteBytes(&pixels)?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &writer.DetachBuffer()?,
            BitmapPixelFormat::Bgra8,
            w,
            h,
        )?;
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
        let lines = engine.RecognizeAsync(&bitmap)?.join()?.Lines()?;
        let mut out = Vec::new();
        for line in lines.into_iter().take(500) {
            let mut bounds = RECT {
                left: w,
                top: h,
                right: 0,
                bottom: 0,
            };
            for word in line.Words()? {
                let b = word.BoundingRect()?;
                bounds.left = bounds.left.min(b.X as i32);
                bounds.top = bounds.top.min(b.Y as i32);
                bounds.right = bounds.right.max((b.X + b.Width).ceil() as i32);
                bounds.bottom = bounds.bottom.max((b.Y + b.Height).ceil() as i32);
            }
            if bounds.right <= bounds.left {
                continue;
            }
            bounds.left += r.left;
            bounds.right += r.left;
            bounds.top += r.top;
            bounds.bottom += r.top;
            out.push(json!({"source":"ocr","text":line.Text()?.to_string(),"bounds":rect(bounds)}));
        }
        Ok(out)
    };
    read().map_err(|_| "ocr")
}
