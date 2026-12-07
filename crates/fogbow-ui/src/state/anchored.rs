//! Placement inside the editor, keeping the whole anchor line unobscured.
use super::tooltip::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Above,
    Below,
}

pub fn room(anchor: Rect, area: Rect, side: Side, gap: f32, margin: f32) -> f32 {
    match side {
        Side::Above => anchor.y - gap - area.y - margin,
        Side::Below => area.y + area.height - margin - anchor.y - anchor.height - gap,
    }
    .max(0.)
}

pub fn place(
    anchor: Rect,
    panel: [f32; 2],
    area: Rect,
    prefer: Side,
    gap: f32,
    margin: f32,
) -> Option<([f32; 2], Side)> {
    if anchor.y < area.y
        || anchor.y + anchor.height > area.y + area.height
        || anchor.x < area.x
        || anchor.x >= area.x + area.width
    {
        return None;
    }
    let other = match prefer {
        Side::Above => Side::Below,
        Side::Below => Side::Above,
    };
    let preferred = room(anchor, area, prefer, gap, margin);
    let opposite = room(anchor, area, other, gap, margin);
    let side = if panel[1] <= preferred {
        prefer
    } else if panel[1] <= opposite || opposite > preferred {
        other
    } else {
        prefer
    };
    let height = panel[1].min(room(anchor, area, side, gap, margin));
    let width = panel[0].min((area.width - margin * 2.).max(0.));
    let x = anchor
        .x
        .min(area.x + area.width - margin - width)
        .max(area.x + margin);
    let y = match side {
        Side::Above => anchor.y - gap - height,
        Side::Below => anchor.y + anchor.height + gap,
    };
    Some(([x, y], side))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn area() -> Rect {
        Rect {
            x: 20.,
            y: 40.,
            width: 600.,
            height: 400.,
        }
    }
    fn anchor(y: f32) -> Rect {
        Rect {
            x: 100.,
            y,
            width: 1.,
            height: 20.,
        }
    }
    #[test]
    fn panel_takes_the_preferred_side_when_it_fits() {
        assert_eq!(
            place(anchor(200.), [150., 50.], area(), Side::Below, 2., 8.),
            Some(([100., 222.], Side::Below))
        );
        assert_eq!(
            place(anchor(200.), [150., 50.], area(), Side::Above, 2., 8.),
            Some(([100., 148.], Side::Above))
        );
    }
    #[test]
    fn panel_flips_when_only_the_other_side_fits() {
        assert_eq!(
            place(anchor(400.), [150., 80.], area(), Side::Below, 2., 8.),
            Some(([100., 318.], Side::Above))
        );
        assert_eq!(
            place(anchor(50.), [150., 80.], area(), Side::Above, 2., 8.),
            Some(([100., 72.], Side::Below))
        );
    }
    #[test]
    fn panel_is_cut_to_the_larger_side_when_neither_fits() {
        assert_eq!(
            place(anchor(200.), [150., 500.], area(), Side::Above, 2., 8.),
            Some(([100., 222.], Side::Below))
        );
        assert_eq!(
            place(anchor(300.), [150., 500.], area(), Side::Below, 2., 8.),
            Some(([100., 48.], Side::Above))
        );
    }
    #[test]
    fn panel_never_overlaps_the_anchor_line() {
        let mut seed = 711_u32;
        for _ in 0..10000 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let a = anchor(50. + (seed % 360) as f32);
            let panel = [100., (seed % 800) as f32];
            for prefer in [Side::Above, Side::Below] {
                let ([x, y], side) = place(a, panel, area(), prefer, 2., 8.).unwrap();
                let height = panel[1].min(room(a, area(), side, 2., 8.));
                assert!(y + height <= a.y || y >= a.y + a.height);
                assert!(x >= area().x && x + panel[0] <= area().x + area().width);
                assert!(y >= area().y && y + height <= area().y + area().height);
            }
        }
    }
    #[test]
    fn panel_is_shifted_left_to_stay_inside_the_area() {
        let a = Rect {
            x: 600.,
            ..anchor(200.)
        };
        assert_eq!(
            place(a, [150., 50.], area(), Side::Below, 2., 8.)
                .unwrap()
                .0[0],
            462.
        );
    }
    #[test]
    fn an_anchor_outside_the_area_gives_no_placement() {
        for a in [
            anchor(39.),
            anchor(421.),
            Rect {
                x: 19.,
                ..anchor(100.)
            },
            Rect {
                x: 620.,
                ..anchor(100.)
            },
        ] {
            assert!(place(a, [150., 50.], area(), Side::Below, 2., 8.).is_none());
        }
    }
}
