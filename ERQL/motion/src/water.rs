//! Water looks in the picture for what it mirrors. The changed shader leaves its normal and its smoothness in that place
//! instead, for rays that find more.
use std::collections::HashMap;

use crate::{Shader, arguments, handles, label, number, result, value};

/// Rows of the constants for reflections: the matrix from the world to the view, and in the third column of the other the
/// roughest surface that still mirrors.
const VIEW: u32 = 8;
const LIMIT: u32 = 22;
/// Added to the smoothness, so that it can't be mistaken for a share.
const MARK: &str = "2.000000e+00";

/// The shader of such water writes: normal in the world, 2 + smoothness.
pub fn water(text: &str) -> Result<String, String> {
    let shader = Shader::read(text)?;
    let body = &shader.body;
    let buffers = handles(body);
    let defined: HashMap<&str, usize> = body.iter().enumerate().filter_map(|(i, l)| Some((result(l)?, i))).collect();
    // The parts of a row of these constants.
    let row = |wanted: u32, column: &str| {
        let loads: Vec<&str> = body
            .iter()
            .filter(|l| {
                arguments(l, "@dx.op.cbufferLoadLegacy.").is_some_and(|a| {
                    a.len() > 2 && buffers.get(value(a[1])) == Some(&0) && number(value(a[2])) == Some(wanted)
                })
            })
            .filter_map(|l| result(l))
            .collect();
        body.iter().filter(|l| l.contains(" = extractvalue ")).find_map(|l| {
            let (rest, part) = l.rsplit_once(", ")?;
            let from = rest.rsplit(" %").next()?;
            (part.trim() == column && loads.contains(&from)).then(|| result(l)).flatten()
        })
    };
    let limit = row(LIMIT, "2").ok_or("the limit isn't there")?;
    // "smoothness < limit" or "limit > smoothness" leads around the whole search.
    let (smooth, rough) = body
        .iter()
        .find_map(|l| {
            let (left, right) = l.split_once(" = fcmp ")?.1.split_once(" float ")?.1.split_once(", ")?;
            let (left, right, limit) = (left.trim(), right.trim(), format!("%{limit}"));
            let smooth = if right == limit { left } else if left == limit { right } else { return None };
            Some((smooth, result(l)?))
        })
        .ok_or("nothing is compared with the limit")?;
    let branch = body.iter().position(|l| l.trim_start().starts_with(&format!("br i1 %{rough}, "))).ok_or("nothing depends on the limit")?;
    let mut normal = Vec::new();
    for column in ["0", "1", "2"] {
        let part = format!("%{}", row(VIEW, column).ok_or("the view isn't there")?);
        // The first product with it: x with a multiplication, the others with one that also adds.
        let factor = body.iter().find_map(|l| {
            let factors: Vec<&str> = if let Some((_, f)) = l.split_once(" = fmul fast float ") {
                f.split(", ").map(str::trim).collect()
            } else {
                let a = arguments(l, "@dx.op.tertiary.")?;
                (value(a[0]) == "46").then(|| a[1..3].iter().map(|a| value(a)).collect())?
            };
            match factors[..] {
                [a, b] if a == part => Some(b),
                [a, b] if b == part => Some(a),
                _ => None,
            }
        });
        normal.push(factor.ok_or("the normal isn't there")?);
    }
    for name in normal.iter().chain([&smooth]).filter_map(|v| v.strip_prefix('%')) {
        if defined.get(name).is_none_or(|at| *at >= branch) {
            return Err("the normal comes too late".into());
        }
    }
    // The last block writes what was found. It writes nothing anymore.
    let last = body.iter().rposition(|l| label(l).is_some()).ok_or("the shader has only one part")?;
    if !body[branch].contains(&format!("label %{},", label(body[last]).unwrap_or_default())) {
        return Err("the search ends in an unexpected way".into());
    }
    let mut out = String::new();
    for (i, line) in body.iter().enumerate() {
        if i == branch {
            out.push_str(&format!("  %w.mark = fadd fast float {smooth}, {MARK}\n"));
            for (column, part) in normal.iter().copied().chain(["%w.mark"]).enumerate() {
                out.push_str(&format!("  call void @dx.op.storeOutput.f32(i32 5, i32 0, i32 0, i8 {column}, float {part})\n"));
            }
            out.push_str(&line.replacen(&format!("%{rough},"), "true,", 1));
        } else if i > last && line.contains("@dx.op.storeOutput.") {
            continue;
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    Ok(shader.write(&out))
}

#[cfg(test)]
mod tests {
    /// As short as such a shader can be. `LIMIT` stands for the comparison with the roughest surface that mirrors.
    const SHADER: &str = r#"define void @main() {
  %1 = call %dx.types.Handle @dx.op.createHandle(i32 57, i8 2, i32 0, i32 0, i1 false)
  %2 = fadd fast float %a, %b
  %3 = fadd fast float %a, %c
  %4 = fadd fast float %b, %c
  %5 = fadd fast float %c, %c
  %6 = call %dx.types.CBufRet.f32 @dx.op.cbufferLoadLegacy.f32(i32 59, %dx.types.Handle %1, i32 22)
  %7 = extractvalue %dx.types.CBufRet.f32 %6, 2
  LIMIT
  br i1 %8, label %18, label %9

; <label>:9                                       ; preds = %0
  %10 = call %dx.types.CBufRet.f32 @dx.op.cbufferLoadLegacy.f32(i32 59, %dx.types.Handle %1, i32 8)
  %11 = extractvalue %dx.types.CBufRet.f32 %10, 0
  %12 = extractvalue %dx.types.CBufRet.f32 %10, 1
  %13 = extractvalue %dx.types.CBufRet.f32 %10, 2
  %14 = fmul fast float %11, %2
  %15 = call float @dx.op.tertiary.f32(i32 46, float %3, float %12, float %14)
  %16 = call float @dx.op.tertiary.f32(i32 46, float %4, float %13, float %15)
  %17 = fadd fast float %16, %15
  br label %18

; <label>:18                                      ; preds = %9, %0
  %19 = phi float [ %17, %9 ], [ 0.000000e+00, %0 ]
  call void @dx.op.storeOutput.f32(i32 5, i32 0, i32 0, i8 0, float %19)
  ret void
}
!dx.resources = !{!1}
!1 = !{null, null, null, null}
"#;

    #[test]
    fn leaves_the_normal() {
        for (limit, smooth) in [("%8 = fcmp fast olt float %5, %7", "%5"), ("%8 = fcmp fast ogt float %7, 0x3FEEB851E0000000", "0x3FEEB851E0000000")] {
            let new = super::water(&SHADER.replace("LIMIT", limit)).unwrap();
            assert!(new.contains(&format!("%w.mark = fadd fast float {smooth}, 2.000000e+00")));
            for (column, value) in ["%2", "%3", "%4", "%w.mark"].iter().enumerate() {
                assert!(new.contains(&format!("storeOutput.f32(i32 5, i32 0, i32 0, i8 {column}, float {value})")));
            }
            assert!(new.contains("br i1 true, label %18, label %9"));
            assert!(!new.contains("float %19)"));
        }
    }

    #[test]
    fn refuses_others() {
        assert!(super::water(&SHADER.replace("LIMIT", "%8 = fcmp fast olt float %5, %3")).is_err());
        assert!(super::water("define void @main() {\n  ret void\n}\n").is_err());
    }
}
