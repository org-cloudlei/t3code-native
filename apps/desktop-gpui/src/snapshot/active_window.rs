//! Picking the frontmost macOS window from the CGWindowList lookup (`ActiveWindow.ts`):
//! helper strips and the window-sharing indicator belong to the content behind them.

use super::accessibility::Rect;
use super::service::ActiveWindow;
use serde::Deserialize;

const HELPER_STRIP_MAX_THICKNESS_RATIO: f64 = 0.25;
// During a ScreenCaptureKit window share macOS adds a titled indicator (66x20 or 31x20) to the
// shared app's own window list, in front of the window being shared.
const SHARING_INDICATOR_TITLE: &str = "Window";
const SHARING_INDICATOR_MAX: (f64, f64) = (100., 28.);

/// The JXA lookup the app runs through `osascript` (`MAC_LOOKUP_SCRIPT`).
#[cfg(target_os = "macos")]
pub const MAC_LOOKUP_SCRIPT: &str = r#"
ObjC.import("CoreGraphics");
ObjC.import("AppKit");
function run() {
  const app = $.NSWorkspace.sharedWorkspace.frontmostApplication;
  if (app.isNil()) return "";
  const pid = app.processIdentifier;
  let ownerName = String(app.localizedName.js || "");
  const list = $.CGWindowListCopyWindowInfo(
    $.kCGWindowListOptionOnScreenOnly | $.kCGWindowListExcludeDesktopElements,
    $.kCGNullWindowID,
  );
  $.CFMakeCollectable(list);
  const count = $.CFArrayGetCount(list);
  const windows = [];
  for (let i = 0; i < count; i++) {
    const w = ObjC.castRefToObject($.CFArrayGetValueAtIndex(list, i));
    if (w.objectForKey("kCGWindowOwnerPID").js !== pid) continue;
    if (w.objectForKey("kCGWindowLayer").js !== 0) continue;
    if (!ownerName) {
      ownerName = String(ObjC.unwrap(w.objectForKey("kCGWindowOwnerName")) || "");
    }
    const b = ObjC.deepUnwrap(w.objectForKey("kCGWindowBounds"));
    windows.push({
      id: w.objectForKey("kCGWindowNumber").js,
      title: String(ObjC.unwrap(w.objectForKey("kCGWindowName")) || ""),
      bounds: { x: b.X, y: b.Y, width: b.Width, height: b.Height },
      alpha: w.objectForKey("kCGWindowAlpha").js,
    });
  }
  return JSON.stringify({
    owner: {
      name: ownerName,
      processId: pid,
      path: String(app.bundleURL.path.js || ""),
      bundleId: String(app.bundleIdentifier.js || ""),
    },
    windows,
  });
}"#;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Owner {
    name: String,
    process_id: f64,
    path: String,
    bundle_id: String,
}

#[derive(Clone, Deserialize)]
struct Window {
    id: f64,
    title: String,
    bounds: Rect,
    alpha: f64,
}

#[derive(Deserialize)]
struct Lookup {
    owner: Owner,
    windows: Vec<Window>,
}

/// The content window of the frontmost app, or `None` when it has none.
pub fn pick_mac_window(output: &str) -> Result<Option<ActiveWindow>, String> {
    let output = output.trim();
    if output.is_empty() {
        return Ok(None);
    }
    let lookup: Lookup = serde_json::from_str(output).map_err(|e| e.to_string())?;
    let visible: Vec<&Window> = lookup
        .windows
        .iter()
        .filter(|w| w.alpha > 0. && w.bounds.width > 0. && w.bounds.height > 0.)
        .collect();
    let strip_of = |strip: &Rect, reference: &Rect| {
        let r = HELPER_STRIP_MAX_THICKNESS_RATIO;
        (strip.x == reference.x
            && strip.width == reference.width
            && strip.y <= reference.y
            && reference.y - strip.y <= reference.height * r
            && strip.height <= strip.width * r
            && strip.height <= reference.height * r)
            || (strip.y == reference.y
                && strip.height == reference.height
                && strip.x <= reference.x
                && reference.x - strip.x <= reference.width * r
                && strip.width <= strip.height * r
                && strip.width <= reference.width * r)
    };
    let window = visible.iter().enumerate().find(|(index, candidate)| {
        if candidate.title == SHARING_INDICATOR_TITLE
            && candidate.bounds.width < SHARING_INDICATOR_MAX.0
            && candidate.bounds.height < SHARING_INDICATOR_MAX.1
        {
            return false;
        }
        if !candidate.title.trim().is_empty() {
            return true;
        }
        !visible
            .iter()
            .skip(index + 1)
            .any(|reference| strip_of(&candidate.bounds, &reference.bounds))
    });
    let Some((_, window)) = window else {
        return Ok(None);
    };
    Ok(Some(ActiveWindow {
        id: window.id as u64,
        title: window.title.clone(),
        bounds: window.bounds,
        owner_name: lookup.owner.name,
        process_id: lookup.owner.process_id as u32,
        path: lookup.owner.path,
        bundle_id: Some(lookup.owner.bundle_id).filter(|b| !b.is_empty()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    type Row<'a> = (u64, &'a str, [f64; 4], f64);

    fn lookup(windows: &[Row]) -> String {
        json!({
            "owner": {"name": "Editor", "processId": 123, "path": "/Applications/Editor.app", "bundleId": "com.example.editor"},
            "windows": windows.iter().map(|(id, title, b, alpha)| json!({
                "id": id, "title": title, "bounds": {"x": b[0], "y": b[1], "width": b[2], "height": b[3]}, "alpha": alpha,
            })).collect::<Vec<_>>(),
        })
        .to_string()
    }

    #[test]
    fn parses_the_frontmost_window() {
        let window = pick_mac_window(&format!("{}\n", lookup(&[(42, "main.ts", [10., 20., 800., 600.], 1.)])))
            .unwrap()
            .unwrap();
        assert_eq!(
            window,
            ActiveWindow {
                id: 42,
                title: "main.ts".into(),
                bounds: Rect::new(10., 20., 800., 600.),
                owner_name: "Editor".into(),
                process_id: 123,
                path: "/Applications/Editor.app".into(),
                bundle_id: Some("com.example.editor".into()),
            }
        );
        assert_eq!(pick_mac_window("").unwrap(), None);
    }

    #[test]
    fn selects_the_content_window_behind_helpers() {
        let cases: Vec<(Vec<Row>, u64)> = vec![
            (
                vec![
                    (1, "", [-1., -44., 1680., 44.], 0.),
                    (2, "", [0., 0., 1680., 68.], 1.),
                    (3, "Document", [0., 0., 1680., 1050.], 1.),
                ],
                3,
            ),
            (
                vec![
                    (75, "", [0., 39., 1800., 41.], 1.),
                    (74, "", [0., 80., 1800., 81.], 1.),
                    (1691, "", [0., 39., 1800., 158.], 1.),
                    (71, "(10) Video - YouTube", [0., 161., 1800., 1008.], 1.),
                ],
                71,
            ),
            (
                vec![
                    (1, "", [-122., -100., 41., 1000.], 1.),
                    (2, "", [-81., -100., 81., 1000.], 1.),
                    (3, "Document", [0., -100., 1008., 1000.], 1.),
                ],
                3,
            ),
            (
                vec![
                    (90, "Window", [1400., 6., 66., 20.], 1.),
                    (91, "", [0., 0., 1512., 32.], 0.),
                    (92, "T3 Code (Nightly)", [0., 33., 1512., 949.], 1.),
                ],
                92,
            ),
            (
                vec![
                    (75, "", [100., 139., 1200., 41.], 1.),
                    (74, "", [100., 180., 1200., 81.], 1.),
                    (71, "Video - YouTube", [100., 261., 1200., 700.], 1.),
                    (80, "Other document", [0., 39., 1800., 1130.], 1.),
                ],
                71,
            ),
        ];
        for (windows, expected) in cases {
            assert_eq!(pick_mac_window(&lookup(&windows)).unwrap().map(|w| w.id), Some(expected));
        }
    }

    #[test]
    fn keeps_a_frontmost_window_ahead_of_a_larger_document() {
        for (title, bounds) in [
            ("", [300., 200., 400., 240.]),
            ("Palette", [0., 0., 800., 50.]),
            ("Window", [0., 0., 400., 24.]),
            ("", [100., 100., 800., 50.]),
            ("", [0., 0., 800., 900.]),
            ("", [0., 1200., 800., 50.]),
            ("", [0., 600., 800., 50.]),
            ("", [0., -300., 800., 50.]),
            ("", [900., 0., 50., 1000.]),
            ("", [400., 0., 50., 1000.]),
            ("", [-250., 0., 50., 1000.]),
        ] {
            let windows = [(1, title, bounds, 1.), (2, "Document", [0., 0., 800., 1000.], 1.)];
            let picked = pick_mac_window(&lookup(&windows)).unwrap().unwrap();
            assert_eq!((picked.id, picked.bounds), (1, Rect::new(bounds[0], bounds[1], bounds[2], bounds[3])));
        }
        let taller = [(1, "", [0., 0., 800., 900.], 1.), (2, "Background document", [0., 0., 800., 4000.], 1.)];
        assert_eq!(pick_mac_window(&lookup(&taller)).unwrap().map(|w| w.id), Some(1));
    }
}
