//! DolDoc sprite rendering, copying, interpolation and transformation.

use super::*;

pub(crate) fn draw_sprite_placeholder(
    dc: *mut CDC,
    mut x: i64,
    mut y: i64,
    mut z: i64,
    color: u32,
) {
    if dc.is_null() {
        return;
    }
    if let Some(ctx) = unsafe { dc.as_ref() }
        && ctx.flags & DCF_TRANSFORMATION != 0
        && let Some(transform) = ctx.transform
    {
        unsafe { transform(dc, &mut x, &mut y, &mut z) };
    }
    let old_color = unsafe { (*dc).color };
    unsafe { (*dc).color = color };
    for offset in -3..=3 {
        unsafe {
            plot(dc, x + offset, y, z);
            plot(dc, x, y + offset, z);
        }
    }
    unsafe { (*dc).color = old_color };
}

pub(crate) const MAX_SPRITE_BYTES: usize = 16 * 1024 * 1024;

pub(crate) unsafe fn sprite_i32(elems: *const u8, offset: usize) -> i32 {
    unsafe { ptr::read_unaligned(elems.add(offset).cast::<i32>()) }
}

pub(crate) unsafe fn sprite_write_i32(elems: *mut u8, offset: usize, value: i32) {
    unsafe { ptr::write_unaligned(elems.add(offset).cast::<i32>(), value) };
}

pub(crate) unsafe fn sprite_element_size(elems: *const u8) -> Option<usize> {
    const BASE: [usize; 30] = [
        1, 2, 3, 5, 17, 1, 1, 9, 9, 13, 17, 5, 17, 25, 13, 25, 29, 5, 5, 5, 5, 9, 9, 17, 9, 21, 17,
        9, 9, 9,
    ];
    let ty = usize::from(unsafe { *elems } & 0x7f);
    let mut size = *BASE.get(ty)?;
    let count = |offset| {
        let value = unsafe { sprite_i32(elems, offset) };
        usize::try_from(value)
            .ok()
            .filter(|value| *value <= 1_000_000)
    };
    match ty {
        9 => size = size.checked_add((count(1)?.checked_mul(3)? + 7) >> 3)?,
        11 => size = size.checked_add(count(1)?.checked_mul(8)?)?,
        17..=20 => size = size.checked_add(count(1)?.checked_mul(12)?)?,
        23 => {
            let width = count(9)?;
            let height = count(13)?;
            size = size.checked_add(((width + 7) & !7).checked_mul(height)?)?;
        }
        24 => {
            size = size.checked_add(count(1)?.checked_mul(12)?)?;
            size = size.checked_add(count(5)?.checked_mul(16)?)?;
        }
        25 => {
            size = size.checked_add(count(13)?.checked_mul(12)?)?;
            size = size.checked_add(count(17)?.checked_mul(16)?)?;
        }
        27..=29 => {
            let mut len = 0usize;
            while len < 65_536 && unsafe { *elems.add(9 + len) } != 0 {
                len += 1;
            }
            if len == 65_536 {
                return None;
            }
            size = size.checked_add(len + 1)?;
        }
        _ => {}
    }
    (size <= MAX_SPRITE_BYTES).then_some(size)
}

pub(crate) unsafe fn sprite_len(elems: *const u8) -> Option<usize> {
    if elems.is_null() || elems as usize <= 4096 {
        return None;
    }
    let mut total = 0usize;
    for _ in 0..65_536 {
        let current = unsafe { elems.add(total) };
        if unsafe { *current } & 0x7f == 0 {
            return Some(total + 1);
        }
        total = total.checked_add(unsafe { sprite_element_size(current) }?)?;
        if total >= MAX_SPRITE_BYTES {
            return None;
        }
    }
    None
}

pub(crate) unsafe fn sprite_plot(dc: *mut CDC, mut x: i64, mut y: i64, mut z: i64) -> bool {
    if let Some(ctx) = unsafe { dc.as_ref() }
        && ctx.flags & DCF_TRANSFORMATION != 0
        && let Some(transform) = ctx.transform
    {
        unsafe { transform(dc, &mut x, &mut y, &mut z) };
    }
    let mut changed = 0;
    if let Some(flags) = unsafe { dc.as_ref() }.map(|ctx| ctx.flags)
        && flags & DCF_SYMMETRY != 0
    {
        let (mut mx, mut my, mut mz) = (x, y, z);
        unsafe { reflect(dc, &mut mx, &mut my, &mut mz) };
        changed += unsafe { plot_brush(dc, mx, my, mz) };
        if flags & DCF_JUST_MIRROR != 0 {
            return changed != 0;
        }
    }
    changed + unsafe { plot_brush(dc, x, y, z) } != 0
}

pub(crate) unsafe fn sprite_line(
    dc: *mut CDC,
    x1: i64,
    y1: i64,
    z1: i64,
    x2: i64,
    y2: i64,
    z2: i64,
) {
    unsafe { tos_GrLine3(dc, x1, y1, z1, x2, y2, z2, 1, 0) };
}

pub(crate) unsafe fn draw_mesh(
    dc: *mut CDC,
    x: i64,
    y: i64,
    z: i64,
    elem: *const u8,
    shifted: bool,
) {
    let (base, vertex_count, triangle_count, shift) = if shifted {
        (
            21usize,
            unsafe { sprite_i32(elem, 13) },
            unsafe { sprite_i32(elem, 17) },
            (
                i64::from(unsafe { sprite_i32(elem, 1) }),
                i64::from(unsafe { sprite_i32(elem, 5) }),
                i64::from(unsafe { sprite_i32(elem, 9) }),
            ),
        )
    } else {
        (
            9usize,
            unsafe { sprite_i32(elem, 1) },
            unsafe { sprite_i32(elem, 5) },
            (0, 0, 0),
        )
    };
    if !(0..=65_536).contains(&vertex_count) || !(0..=65_536).contains(&triangle_count) {
        return;
    }
    let transformed = unsafe { (*dc).flags & DCF_TRANSFORMATION != 0 };
    let screen_shift = shifted && transformed;
    let old_color = unsafe { (*dc).color };
    let old_translation = unsafe { ((*dc).x, (*dc).y, (*dc).z) };
    if screen_shift {
        unsafe {
            (*dc).x = (*dc)
                .x
                .saturating_add(shift.0.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32);
            (*dc).y = (*dc)
                .y
                .saturating_add(shift.1.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32);
            (*dc).z = (*dc)
                .z
                .saturating_add(shift.2.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32);
        }
    }
    let origin = if screen_shift {
        (x, y, z)
    } else {
        (
            x.saturating_add(shift.0),
            y.saturating_add(shift.1),
            z.saturating_add(shift.2),
        )
    };
    let vertices = unsafe { elem.add(base) };
    let triangles = unsafe { vertices.add(vertex_count as usize * 12) };
    for triangle in 0..triangle_count as usize {
        let tri = unsafe { triangles.add(triangle * 16) };
        let color = unsafe { sprite_i32(tri, 0) };
        let indices = [
            unsafe { sprite_i32(tri, 4) },
            unsafe { sprite_i32(tri, 8) },
            unsafe { sprite_i32(tri, 12) },
        ];
        if indices
            .iter()
            .any(|index| *index < 0 || *index >= vertex_count)
        {
            continue;
        }
        let mut points = [CD3I32 { x: 0, y: 0, z: 0 }; 3];
        for (point, index) in points.iter_mut().zip(indices) {
            let vertex = unsafe { vertices.add(index as usize * 12) };
            point.x = unsafe { sprite_i32(vertex, 0) }
                .saturating_add(origin.0.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32);
            point.y = unsafe { sprite_i32(vertex, 4) }
                .saturating_add(origin.1.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32);
            point.z = unsafe { sprite_i32(vertex, 8) }
                .saturating_add(origin.2.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32);
        }
        let transformed = points.map(|point| unsafe { transformed_point(dc, point) });
        let flags = unsafe { (*dc).flags };
        if flags & DCF_SYMMETRY != 0 {
            let mut mirrored = transformed;
            for point in &mut mirrored {
                let (mut mx, mut my, mut mz) =
                    (i64::from(point.x), i64::from(point.y), i64::from(point.z));
                unsafe { reflect(dc, &mut mx, &mut my, &mut mz) };
                point.x = mx.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
                point.y = my.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
                point.z = mz.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            }
            let mirrored_winding = [mirrored[0], mirrored[2], mirrored[1]];
            unsafe {
                light_triangle(dc, &mirrored_winding, color as u32);
                fill_polygon_pixels(dc, &mirrored_winding);
            }
            if flags & DCF_JUST_MIRROR != 0 {
                continue;
            }
        }
        unsafe {
            light_triangle(dc, &transformed, color as u32);
            fill_polygon_pixels(dc, &transformed);
        }
    }
    unsafe {
        (*dc).color = old_color;
        if screen_shift {
            ((*dc).x, (*dc).y, (*dc).z) = old_translation;
        }
    }
}

pub(crate) unsafe fn sprite_poly_point(dc: *mut CDC, x: i64, y: i64, z: i64, elem: *const u8) {
    const X_OFFSETS: [i64; 8] = [-1, 0, 1, -1, 1, -1, 0, 1];
    const Y_OFFSETS: [i64; 8] = [-1, -1, -1, 0, 0, 1, 1, 1];
    let count = unsafe { sprite_i32(elem, 1) }.clamp(0, 1_000_000) as usize;
    let mut px = x + i64::from(unsafe { sprite_i32(elem, 5) });
    let mut py = y + i64::from(unsafe { sprite_i32(elem, 9) });
    unsafe { sprite_plot(dc, px, py, z) };
    for index in 0..count {
        let bit = index * 3;
        let mut direction = 0_u8;
        for component in 0..3 {
            let bit_index = bit + component;
            let byte = unsafe { *elem.add(13 + bit_index / 8) };
            direction |= ((byte >> (bit_index % 8)) & 1) << component;
        }
        px += X_OFFSETS[usize::from(direction)];
        py += Y_OFFSETS[usize::from(direction)];
        unsafe { sprite_plot(dc, px, py, z) };
    }
}

pub(crate) unsafe fn sprite_text(dc: *mut CDC, x: i64, y: i64, z: i64, elem: *const u8, ty: u8) {
    let mut tx = x + i64::from(unsafe { sprite_i32(elem, 1) });
    let mut ty_pos = y + i64::from(unsafe { sprite_i32(elem, 5) });
    let mut tz = z;
    if unsafe { (*dc).flags & DCF_TRANSFORMATION != 0 }
        && let Some(transform) = unsafe { (*dc).transform }
    {
        unsafe { transform(dc, &mut tx, &mut ty_pos, &mut tz) };
    }
    let text = unsafe { CStr::from_ptr(elem.add(9).cast()) }.to_bytes();
    // TempleOS GrPrint3 transforms the anchor and then draws through its 2D
    // text path, so the transformed depth is intentionally not retained.
    let text_z = 0;
    match ty {
        27 => {
            unsafe { draw_text_literal(dc, tx, ty_pos, text_z, text) };
        }
        28 => {
            let (width, height) = text_dimensions(text);
            unsafe {
                draw_text_literal(dc, tx, ty_pos, text_z, text);
                raster_line(
                    dc,
                    tx - 2,
                    ty_pos - 2,
                    text_z,
                    tx + width + 2,
                    ty_pos - 2,
                    text_z,
                    1,
                    0,
                );
                raster_line(
                    dc,
                    tx + width + 2,
                    ty_pos - 2,
                    text_z,
                    tx + width + 2,
                    ty_pos + height + 2,
                    text_z,
                    1,
                    0,
                );
                raster_line(
                    dc,
                    tx + width + 2,
                    ty_pos + height + 2,
                    text_z,
                    tx - 2,
                    ty_pos + height + 2,
                    text_z,
                    1,
                    0,
                );
                raster_line(
                    dc,
                    tx - 2,
                    ty_pos + height + 2,
                    text_z,
                    tx - 2,
                    ty_pos - 2,
                    text_z,
                    1,
                    0,
                );
            }
        }
        29 => {
            let (width, height) = text_dimensions(text);
            let dx = (width / 2 + 2).max(tos_abi::FONT_WIDTH + 2);
            let dy = (height / 2 + tos_abi::FONT_HEIGHT + 2).max(tos_abi::FONT_HEIGHT + 2);
            unsafe {
                draw_text_literal(dc, tx - width / 2, ty_pos - height / 2, text_z, text);
                raster_line(dc, tx, ty_pos - dy, text_z, tx + dx, ty_pos, text_z, 1, 0);
                raster_line(dc, tx + dx, ty_pos, text_z, tx, ty_pos + dy, text_z, 1, 0);
                raster_line(dc, tx, ty_pos + dy, text_z, tx - dx, ty_pos, text_z, 1, 0);
                raster_line(dc, tx - dx, ty_pos, text_z, tx, ty_pos - dy, text_z, 1, 0);
            }
        }
        _ => {}
    }
}

pub(crate) unsafe fn draw_sprite(
    dc: *mut CDC,
    mut x: i64,
    mut y: i64,
    mut z: i64,
    elems: *mut u8,
    just_one: bool,
) -> bool {
    if dc.is_null() || unsafe { sprite_len(elems) }.is_none() {
        return false;
    }
    let old_color = unsafe { (*dc).color };
    let old_thick = unsafe { (*dc).thick };
    let old_flags = unsafe { (*dc).flags };
    let old_symmetry = unsafe {
        (
            (*dc).sym_x,
            (*dc).sym_y,
            (*dc).sym_z,
            (*dc).sym_nx,
            (*dc).sym_ny,
            (*dc).sym_nz,
        )
    };
    let mut offset = 0usize;
    loop {
        let elem = unsafe { elems.add(offset) };
        let ty = unsafe { *elem } & 0x7f;
        if ty == 0 {
            break;
        }
        match ty {
            1 => unsafe {
                (*dc).color =
                    (*dc).color & !(COLORROP_COLORS_MASK | ROPF_DITHER) | u32::from(*elem.add(1));
            },
            2 => unsafe {
                (*dc).color = (*dc).color & !COLORROP_COLORS_MASK
                    | u32::from(*elem.add(1))
                    | u32::from(*elem.add(2)) << 16
                    | ROPF_DITHER;
            },
            3 => unsafe { (*dc).thick = sprite_i32(elem, 1).max(1) },
            4 => {
                let x1 = x + i64::from(unsafe { sprite_i32(elem, 1) });
                let y1 = y + i64::from(unsafe { sprite_i32(elem, 5) });
                let x2 = x + i64::from(unsafe { sprite_i32(elem, 9) });
                let y2 = y + i64::from(unsafe { sprite_i32(elem, 13) });
                if unsafe { tos_DCSymmetry3Set(dc, x1, y1, z, x2, y2, z, x2, y2, z + 1) } != 0 {
                    unsafe { (*dc).flags |= DCF_SYMMETRY };
                } else {
                    unsafe { (*dc).flags &= !DCF_SYMMETRY };
                }
            }
            5 => unsafe {
                if (*dc).flags & DCF_TRANSFORMATION == 0 {
                    x -= i64::from((*dc).x);
                    y -= i64::from((*dc).y);
                    z -= i64::from((*dc).z);
                }
                (*dc).flags |= DCF_TRANSFORMATION;
            },
            6 => unsafe {
                if (*dc).flags & DCF_TRANSFORMATION != 0 {
                    x += i64::from((*dc).x);
                    y += i64::from((*dc).y);
                    z += i64::from((*dc).z);
                }
                (*dc).flags &= !DCF_TRANSFORMATION;
            },
            7 => {
                x += i64::from(unsafe { sprite_i32(elem, 1) });
                y += i64::from(unsafe { sprite_i32(elem, 5) });
            }
            8 => {
                unsafe {
                    sprite_plot(
                        dc,
                        x + i64::from(sprite_i32(elem, 1)),
                        y + i64::from(sprite_i32(elem, 5)),
                        z,
                    )
                };
            }
            9 => unsafe { sprite_poly_point(dc, x, y, z, elem) },
            10 | 26 => {
                let x1 = x + i64::from(unsafe { sprite_i32(elem, 1) });
                let y1 = y + i64::from(unsafe { sprite_i32(elem, 5) });
                let x2 = x + i64::from(unsafe { sprite_i32(elem, 9) });
                let y2 = y + i64::from(unsafe { sprite_i32(elem, 13) });
                if ty == 26 {
                    unsafe { tos_GrArrow3(dc, x1, y1, z, x2, y2, z, 2.75, 1, 0) };
                } else {
                    unsafe { sprite_line(dc, x1, y1, z, x2, y2, z) };
                }
            }
            11 => {
                let count = unsafe { sprite_i32(elem, 1) }.clamp(0, 65_536) as usize;
                for point in 1..count {
                    let a = unsafe { elem.add(5 + (point - 1) * 8) };
                    let b = unsafe { elem.add(5 + point * 8) };
                    unsafe {
                        sprite_line(
                            dc,
                            x + i64::from(sprite_i32(a, 0)),
                            y + i64::from(sprite_i32(a, 4)),
                            z,
                            x + i64::from(sprite_i32(b, 0)),
                            y + i64::from(sprite_i32(b, 4)),
                            z,
                        )
                    };
                }
            }
            12 | 13 => {
                let x1 = x + i64::from(unsafe { sprite_i32(elem, 1) });
                let y1 = y + i64::from(unsafe { sprite_i32(elem, 5) });
                let width = i64::from(unsafe { sprite_i32(elem, 9) })
                    - i64::from(unsafe { sprite_i32(elem, 1) });
                let height = i64::from(unsafe { sprite_i32(elem, 13) })
                    - i64::from(unsafe { sprite_i32(elem, 5) });
                let angle = if ty == 13 {
                    -f64::from_bits(unsafe { ptr::read_unaligned(elem.add(17).cast::<u64>()) })
                } else {
                    0.0
                };
                let (sin, cos) = angle.sin_cos();
                let point = |px: i64, py: i64| CD3I32 {
                    x: (x1 as f64 + px as f64 * cos - py as f64 * sin)
                        .round()
                        .clamp(f64::from(i32::MIN), f64::from(i32::MAX))
                        as i32,
                    y: (y1 as f64 + px as f64 * sin + py as f64 * cos)
                        .round()
                        .clamp(f64::from(i32::MIN), f64::from(i32::MAX))
                        as i32,
                    z: z.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
                };
                let rectangle = [
                    point(0, 0),
                    point(width, 0),
                    point(width, height),
                    point(0, height),
                ];
                unsafe { tos_GrFillPoly3(dc, 4, rectangle.as_ptr()) };
            }
            14..=16 => {
                let cx = x + i64::from(unsafe { sprite_i32(elem, 1) });
                let cy = y + i64::from(unsafe { sprite_i32(elem, 5) });
                let (rx, ry, angle, sides) = match ty {
                    14 => {
                        let radius = f64::from(unsafe { sprite_i32(elem, 9) }.abs());
                        (radius, radius, 0.0, 32usize)
                    }
                    15 => (
                        f64::from(unsafe { sprite_i32(elem, 9) }.abs()),
                        f64::from(unsafe { sprite_i32(elem, 13) }.abs()),
                        f64::from_bits(unsafe { ptr::read_unaligned(elem.add(17).cast::<u64>()) }),
                        32,
                    ),
                    _ => (
                        f64::from(unsafe { sprite_i32(elem, 9) }.abs()),
                        f64::from(unsafe { sprite_i32(elem, 13) }.abs()),
                        f64::from_bits(unsafe { ptr::read_unaligned(elem.add(17).cast::<u64>()) }),
                        unsafe { sprite_i32(elem, 25) }.clamp(3, 256) as usize,
                    ),
                };
                let mut previous = None;
                for point in 0..=sides {
                    let theta = angle + std::f64::consts::TAU * point as f64 / sides as f64;
                    let current = (
                        cx + (rx * theta.cos()).round() as i64,
                        cy + (ry * theta.sin()).round() as i64,
                    );
                    if let Some((px, py)) = previous {
                        unsafe { sprite_line(dc, px, py, z, current.0, current.1, z) };
                    }
                    previous = Some(current);
                }
            }
            23 => {
                let bx = x + i64::from(unsafe { sprite_i32(elem, 1) });
                let by = y + i64::from(unsafe { sprite_i32(elem, 5) });
                let width = unsafe { sprite_i32(elem, 9) }.clamp(0, 4096) as usize;
                let height = unsafe { sprite_i32(elem, 13) }.clamp(0, 4096) as usize;
                let stride = (width + 7) & !7;
                for iy in 0..height {
                    for ix in 0..width {
                        let color = unsafe { *elem.add(17 + iy * stride + ix) };
                        if color != u8::MAX {
                            unsafe { (*dc).color = u32::from(color) };
                            unsafe { sprite_plot(dc, bx + ix as i64, by + iy as i64, z) };
                        }
                    }
                }
            }
            24 => unsafe { draw_mesh(dc, x, y, z, elem, false) },
            25 => unsafe { draw_mesh(dc, x, y, z, elem, true) },
            27..=29 => unsafe { sprite_text(dc, x, y, z, elem, ty) },
            _ => {}
        }
        if just_one {
            break;
        }
        let Some(size) = (unsafe { sprite_element_size(elem) }) else {
            break;
        };
        offset += size;
    }
    unsafe {
        (*dc).color = old_color;
        (*dc).thick = old_thick;
        (*dc).sym_x = old_symmetry.0;
        (*dc).sym_y = old_symmetry.1;
        (*dc).sym_z = old_symmetry.2;
        (*dc).sym_nx = old_symmetry.3;
        (*dc).sym_ny = old_symmetry.4;
        (*dc).sym_nz = old_symmetry.5;
        (*dc).flags = (*dc).flags & !(DCF_SYMMETRY | DCF_TRANSFORMATION)
            | old_flags & (DCF_SYMMETRY | DCF_TRANSFORMATION);
    }
    true
}

#[unsafe(no_mangle)]
/// Draw a TempleOS sprite stream into a device context.
///
/// # Safety
///
/// `dc` must be null or point to a valid device context, and `elems` must be
/// null, a recognized opaque sprite handle, or a readable terminated sprite
/// stream.
pub unsafe extern "C" fn tos_Sprite3(
    dc: *mut CDC,
    x: i64,
    y: i64,
    z: i64,
    elems: *mut u8,
    just_one: i64,
) {
    if !elems.is_null() && !unsafe { draw_sprite(dc, x, y, z, elems, just_one != 0) } {
        draw_sprite_placeholder(dc, x, y, z, tos_abi::YELLOW);
    }
}

#[unsafe(no_mangle)]
/// Draw a sprite using a caller-provided TempleOS transformation matrix.
///
/// # Safety
///
/// `dc`, `elems`, and `m` must be null or valid for the reads and writes
/// performed by this function. A non-null matrix must contain 16 `i64`s.
pub unsafe extern "C" fn tos_Sprite3Mat4x4B(
    dc: *mut CDC,
    x: i64,
    y: i64,
    z: i64,
    elems: *mut u8,
    m: *mut i64,
) {
    let dc = resolve_dc(dc);
    if dc.is_null() || elems.is_null() || m.is_null() {
        return;
    }
    let (old_r, old_transform) = unsafe {
        let ctx = &mut *dc;
        let old = (ctx.r, ctx.flags & DCF_TRANSFORMATION);
        ctx.flags |= DCF_TRANSFORMATION;
        old
    };
    let mut composed = [0_i64; 16];
    let mut local = [0_i64; 16];
    unsafe { ptr::copy_nonoverlapping(m, local.as_mut_ptr(), 16) };
    unsafe { tos_runtime::tos_Mat4x4TranslationAdd(local.as_mut_ptr(), x, y, z) };
    unsafe {
        tos_runtime::tos_Mat4x4MulMat4x4Equ(composed.as_mut_ptr(), old_r, local.as_ptr());
        (*dc).r = composed.as_mut_ptr();
    }
    unsafe { tos_Sprite3(dc, 0, 0, 0, elems, 0) };
    unsafe {
        (*dc).r = old_r;
        (*dc).flags = (*dc).flags & !DCF_TRANSFORMATION | old_transform;
    }
}

#[unsafe(no_mangle)]
/// Render a sprite into a newly allocated device context.
///
/// # Safety
///
/// `elems` must be null, a recognized opaque sprite handle, or a readable
/// terminated sprite stream. The returned context belongs to the caller.
pub unsafe extern "C" fn tos_Sprite2DC(elems: *mut u8) -> *mut CDC {
    if elems.is_null() {
        return ptr::null_mut();
    }
    let scratch = tos_DCNew(i64::from(i32::MAX), i64::from(i32::MAX), ptr::null_mut(), 1);
    if scratch.is_null() {
        return ptr::null_mut();
    }
    unsafe {
        (*scratch).flags |= DCF_RECORD_EXTENTS;
        (*scratch).min_x = i64::MAX;
        (*scratch).max_x = i64::MIN;
        (*scratch).min_y = i64::MAX;
        (*scratch).max_y = i64::MIN;
    }
    let origin = i64::from(i32::MAX / 2);
    unsafe { tos_Sprite3(scratch, origin, origin, origin, elems, 0) };
    let (min_x, max_x, min_y, max_y) = unsafe {
        (
            (*scratch).min_x - origin,
            (*scratch).max_x - origin,
            (*scratch).min_y - origin,
            (*scratch).max_y - origin,
        )
    };
    unsafe { tos_DCDel(scratch) };
    let width = if min_x <= max_x { max_x - min_x + 1 } else { 1 };
    let height = if min_y <= max_y { max_y - min_y + 1 } else { 1 };
    let result = tos_DCNew(width, height, ptr::null_mut(), 0);
    if result.is_null() {
        return ptr::null_mut();
    }
    unsafe {
        tos_Sprite3(
            result,
            if min_x <= max_x { -min_x } else { 0 },
            if min_y <= max_y { -min_y } else { 0 },
            0,
            elems,
            0,
        )
    };
    result
}

#[unsafe(no_mangle)]
/// Draw a sprite with its origin stored in the device context.
///
/// # Safety
///
/// `dc` must point to a writable device context and `elems` must be a readable
/// terminated sprite stream or recognized opaque sprite handle.
pub unsafe extern "C" fn tos_Sprite3B(dc: *mut CDC, x: i64, y: i64, z: i64, elems: *mut u8) {
    if elems.is_null() || dc.is_null() {
        return;
    }
    let (old_x, old_y, old_z, old_transform) = unsafe {
        let ctx = &mut *dc;
        let old = (ctx.x, ctx.y, ctx.z, ctx.flags & DCF_TRANSFORMATION);
        ctx.x = x.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        ctx.y = y.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        ctx.z = z.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        ctx.flags |= DCF_TRANSFORMATION;
        old
    };
    if !unsafe { draw_sprite(dc, 0, 0, 0, elems, false) } {
        draw_sprite_placeholder(dc, x, y, z, tos_abi::LTGRAY);
    }
    unsafe {
        (*dc).x = old_x;
        (*dc).y = old_y;
        (*dc).z = old_z;
        (*dc).flags = (*dc).flags & !DCF_TRANSFORMATION | old_transform;
    }
}

pub(crate) unsafe fn owned_sprite_copy(source: *const u8) -> *mut u8 {
    let Some(len) = (unsafe { sprite_len(source) }) else {
        return ptr::null_mut();
    };
    let result = unsafe { tos_runtime::tos_CAlloc(len as i64, ptr::null_mut()) };
    if !result.is_null() {
        unsafe { ptr::copy_nonoverlapping(source, result, len) };
    }
    result
}

pub(crate) unsafe fn mutate_sprite_points(
    elems: *mut u8,
    mut transform: impl FnMut(&mut i64, &mut i64, &mut i64),
) {
    let Some(_) = (unsafe { sprite_len(elems) }) else {
        return;
    };
    let mut offset = 0usize;
    loop {
        let elem = unsafe { elems.add(offset) };
        let ty = unsafe { *elem } & 0x7f;
        if ty == 0 {
            break;
        }
        let mut transform_at = |x_offset: usize, y_offset: usize, z_offset: Option<usize>| {
            let (mut x, mut y, mut z) = (
                i64::from(unsafe { sprite_i32(elem, x_offset) }),
                i64::from(unsafe { sprite_i32(elem, y_offset) }),
                z_offset
                    .map(|offset| i64::from(unsafe { sprite_i32(elem, offset) }))
                    .unwrap_or(0),
            );
            transform(&mut x, &mut y, &mut z);
            unsafe {
                sprite_write_i32(
                    elem,
                    x_offset,
                    x.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
                );
                sprite_write_i32(
                    elem,
                    y_offset,
                    y.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
                );
                if let Some(offset) = z_offset {
                    sprite_write_i32(
                        elem,
                        offset,
                        z.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
                    );
                }
            }
        };
        match ty {
            4 | 10 | 26 => {
                transform_at(9, 13, None);
                transform_at(1, 5, None);
            }
            8 | 21 | 22 | 27..=29 => transform_at(1, 5, None),
            11 => {
                let count = unsafe { sprite_i32(elem, 1) }.max(0) as usize;
                for point in 0..count.min(65_536) {
                    transform_at(5 + point * 8, 9 + point * 8, None);
                }
            }
            17..=20 => {
                let count = unsafe { sprite_i32(elem, 1) }.max(0) as usize;
                for point in 0..count.min(65_536) {
                    let base = 5 + point * 12;
                    transform_at(base, base + 4, Some(base + 8));
                }
            }
            24 => {
                let count = unsafe { sprite_i32(elem, 1) }.max(0) as usize;
                for point in 0..count.min(65_536) {
                    let base = 9 + point * 12;
                    transform_at(base, base + 4, Some(base + 8));
                }
            }
            25 => {
                transform_at(1, 5, Some(9));
                let count = unsafe { sprite_i32(elem, 13) }.max(0) as usize;
                for point in 0..count.min(65_536) {
                    let base = 21 + point * 12;
                    transform_at(base, base + 4, Some(base + 8));
                }
            }
            _ => {}
        }
        let Some(size) = (unsafe { sprite_element_size(elem) }) else {
            break;
        };
        offset += size;
    }
}

#[unsafe(no_mangle)]
/// Allocate an interpolated copy of two compatible sprite streams.
///
/// # Safety
///
/// `a` and `b` must each be recognized opaque sprite handles or readable
/// terminated sprite streams. The returned allocation belongs to the caller.
pub unsafe extern "C" fn tos_SpriteInterpolate(t: f64, a: *mut u8, b: *mut u8) -> *mut u8 {
    let a_len = unsafe { sprite_len(a) };
    let b_len = unsafe { sprite_len(b) };
    let source = if t < 0.5 { a } else { b };
    let result = unsafe { owned_sprite_copy(source) };
    if result.is_null() || a_len.is_none() || a_len != b_len {
        return result;
    }
    unsafe {
        let mut ao = 0usize;
        let mut bo = 0usize;
        let mut ro = 0usize;
        loop {
            let ae = a.add(ao);
            let be = b.add(bo);
            let re = result.add(ro);
            let ty = *ae & 0x7f;
            if ty == 0 || ty != (*be & 0x7f) {
                break;
            }
            let interpolate_i32 = |offset: usize| {
                let from = sprite_i32(ae, offset);
                let to = sprite_i32(be, offset);
                let value = f64::from(from) + (f64::from(to) - f64::from(from)) * t;
                sprite_write_i32(
                    re,
                    offset,
                    value
                        .round()
                        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32,
                );
            };
            let interpolate_points = |base: usize, count: usize, dimensions: usize| {
                for point in 0..count.min(65_536) {
                    for component in 0..dimensions {
                        interpolate_i32(base + point * dimensions * 4 + component * 4);
                    }
                }
            };
            match ty {
                4 | 10 | 12 | 13 | 26 => {
                    interpolate_i32(9);
                    interpolate_i32(13);
                    interpolate_i32(1);
                    interpolate_i32(5);
                    if ty == 13 {
                        let from = f64::from_bits(ptr::read_unaligned(ae.add(17).cast::<u64>()));
                        let to = f64::from_bits(ptr::read_unaligned(be.add(17).cast::<u64>()));
                        ptr::write_unaligned(
                            re.add(17).cast::<u64>(),
                            (from + (to - from) * t).to_bits(),
                        );
                    }
                }
                7 | 8 | 21 | 22 | 27..=29 => {
                    interpolate_i32(1);
                    interpolate_i32(5);
                }
                9 => {
                    interpolate_i32(5);
                    interpolate_i32(9);
                }
                11 if sprite_i32(ae, 1) == sprite_i32(be, 1) => {
                    interpolate_points(5, sprite_i32(ae, 1).max(0) as usize, 2);
                }
                14 => {
                    interpolate_i32(1);
                    interpolate_i32(5);
                    interpolate_i32(9);
                }
                15 | 16 => {
                    for field in [1, 5, 9, 13] {
                        interpolate_i32(field);
                    }
                }
                23 => {
                    interpolate_i32(1);
                    interpolate_i32(5);
                }
                17..=20 if sprite_i32(ae, 1) == sprite_i32(be, 1) => {
                    interpolate_points(5, sprite_i32(ae, 1).max(0) as usize, 3);
                }
                24 if sprite_i32(ae, 1) == sprite_i32(be, 1) => {
                    interpolate_points(9, sprite_i32(ae, 1).max(0) as usize, 3);
                }
                25 if sprite_i32(ae, 13) == sprite_i32(be, 13) => {
                    interpolate_points(21, sprite_i32(ae, 13).max(0) as usize, 3);
                }
                _ => {}
            }
            let Some(size) = sprite_element_size(ae) else {
                break;
            };
            ao += size;
            bo += size;
            ro += size;
        }
    }
    result
}

#[unsafe(no_mangle)]
/// Allocate and transform a copy of a sprite stream.
///
/// # Safety
///
/// `elems` must be a recognized opaque sprite handle or readable terminated
/// sprite stream. `r` must be null or point to 16 readable `i64`s. The returned
/// allocation belongs to the caller.
pub unsafe extern "C" fn tos_SpriteTransform(elems: *mut u8, r: *mut i64) -> *mut u8 {
    let result = unsafe { owned_sprite_copy(elems) };
    if result.is_null() || r.is_null() {
        return result;
    }
    unsafe {
        mutate_sprite_points(result, |x, y, z| tos_runtime::tos_Mat4x4MulXYZ(r, x, y, z));
    }
    result
}
