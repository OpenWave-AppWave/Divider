use super::layout::{Axis, CardRef, Child, LayoutNode, MAX_LEAVES, Node};
use super::placement::{Placement, Snapshot, capture, cascade, fit, resolve, torn_off};
use super::quake::{
    Hotkey, Key, Named, QuakeState, RectPx, Step, Visible, height_of, passes_through, quake_frame,
    reveal_height, virtual_key,
};
use super::state::{
    ExplorerMode, PanelSide, QuakeRecord, WindowLock, WindowRecord, WindowsFile, load, new_id,
};
use super::tearoff::{Landing, Release, classify_drop};
use super::{Monitor, Point, Rect, Size, monitor_at, primary_index};
use crate::updater::PaneRef;

// ----- monitors ----------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Bar {
    Bottom,
    Left,
    Top,
    AutoHide,
}

fn mon(x: f32, y: f32, w: f32, h: f32, bar: Bar, primary: bool, uuid: &str) -> Monitor {
    let bounds = Rect::new(x, y, w, h);
    let t = 40.;
    let work_area = match bar {
        Bar::Bottom => Rect::new(x, y, w, h - t),
        Bar::Top => Rect::new(x, y + t, w, h - t),
        Bar::Left => Rect::new(x + t, y, w - t, h),
        Bar::AutoHide => bounds,
    };
    Monitor {
        uuid: (!uuid.is_empty()).then(|| uuid.to_owned()),
        bounds,
        work_area,
        primary,
    }
}

fn placed(m: &Monitor, ox: f32, oy: f32, w: f32, h: f32, maximized: bool) -> Placement {
    Placement {
        monitor_uuid: m.uuid.clone(),
        monitor_bounds: m.bounds,
        offset: Point { x: ox, y: oy },
        size: Size { w, h },
        maximized,
    }
}

/// Scales of 100–175 % as logical sizes of a 2560 × 1440 panel.
fn scaled(scale: f32, bar: Bar) -> Monitor {
    mon(0., 0., 2560. / scale, 1440. / scale, bar, true, "scaled")
}

/// The SC-002 matrix (research R6): every case opens inside one work area, at least the minimum.
#[test]
fn placement_matrix_always_lands_inside_a_work_area() {
    let bars = [Bar::Bottom, Bar::Left, Bar::Top, Bar::AutoHide];
    let mut cases: Vec<(Vec<Monitor>, Option<Placement>)> = Vec::new();
    for bar in bars {
        for scale in [1.0, 1.25, 1.5, 1.75] {
            let m = scaled(scale, bar);
            // Saved larger than the work area, partly off-screen, normal, nothing saved.
            cases.push((
                vec![m.clone()],
                Some(placed(&m, 0., 0., 4000., 3000., false)),
            ));
            cases.push((
                vec![m.clone()],
                Some(placed(&m, -300., -200., 800., 600., false)),
            ));
            cases.push((
                vec![m.clone()],
                Some(placed(&m, 900., 500., 800., 600., true)),
            ));
            cases.push((vec![m.clone()], None));
        }
        // Monitor left of and above the primary (negative origins), portrait.
        let primary = mon(0., 0., 1920., 1080., bar, true, "p");
        let left = mon(-1080., -400., 1080., 1920., bar, false, "left");
        let above = mon(0., -1440., 2560., 1440., bar, false, "above");
        let monitors = vec![primary.clone(), left.clone(), above.clone()];
        cases.push((
            monitors.clone(),
            Some(placed(&left, 100., 1500., 900., 700., false)),
        ));
        cases.push((
            monitors.clone(),
            Some(placed(&above, 2400., 50., 1200., 900., false)),
        ));
        cases.push((
            monitors.clone(),
            Some(placed(&left, -50., -50., 2000., 2500., true)),
        ));
        // Monitor gone: the saved one is not connected any more.
        let gone = mon(5000., 0., 1920., 1080., bar, false, "gone");
        cases.push((
            vec![primary.clone()],
            Some(placed(&gone, 100., 100., 1600., 1000., false)),
        ));
    }
    assert!(cases.len() >= 40, "{} cases", cases.len());
    for (i, (monitors, saved)) in cases.iter().enumerate() {
        let o = resolve(saved.as_ref(), monitors).expect("monitors exist");
        let work = monitors[o.monitor].work_area;
        assert!(
            work.contains_rect(&o.bounds, 0.01),
            "case {i}: {:?} outside {work:?}",
            o.bounds
        );
        assert!(
            o.bounds.w >= 400f32.min(work.w) && o.bounds.h >= 300f32.min(work.h),
            "case {i}: {:?} below the minimum",
            o.bounds
        );
    }
}

#[test]
fn a_matched_monitor_keeps_the_offset_and_size() {
    let primary = mon(0., 0., 1920., 1080., Bar::Bottom, true, "p");
    let left = mon(-1920., 0., 1920., 1080., Bar::Bottom, false, "l");
    let saved = placed(&left, 100., 80., 1200., 800., false);
    let o = resolve(Some(&saved), &[primary, left]).expect("opens");
    assert_eq!(o.monitor, 1);
    assert_eq!(o.bounds, Rect::new(-1820., 80., 1200., 800.));
    assert!(!o.maximized);
}

#[test]
fn a_renumbered_monitor_matches_by_its_bounds() {
    let primary = mon(0., 0., 1920., 1080., Bar::Bottom, true, "p");
    let mut right = mon(1920., 0., 2560., 1440., Bar::Bottom, false, "new-uuid");
    let mut saved = placed(&right, 300., 200., 1000., 700., true);
    saved.monitor_uuid = Some("old-uuid".into());
    right.bounds.x += 0.5; // rounding between runs
    let o = resolve(Some(&saved), &[primary, right]).expect("opens");
    assert_eq!(o.monitor, 1);
    assert!(o.maximized);
    assert!((o.bounds.x - 2220.5).abs() < 0.01);
}

#[test]
fn a_gone_monitor_centres_on_the_primary() {
    let primary = mon(0., 0., 1920., 1080., Bar::Bottom, true, "p");
    let gone = mon(-2560., 0., 2560., 1440., Bar::Bottom, false, "g");
    let o = resolve(
        Some(&placed(&gone, 10., 10., 1000., 600., false)),
        &[primary],
    )
    .expect("opens");
    assert_eq!(o.monitor, 0);
    assert_eq!(o.bounds, Rect::new(460., 220., 1000., 600.));
}

#[test]
fn first_run_is_1440_by_900_or_90_percent() {
    let big = mon(0., 0., 2560., 1440., Bar::AutoHide, true, "");
    let o = resolve(None, &[big]).expect("opens");
    assert_eq!(o.bounds.size(), Size { w: 1440., h: 900. });
    let laptop = mon(0., 0., 1280., 800., Bar::AutoHide, true, "");
    let o = resolve(None, &[laptop]).expect("opens");
    assert_eq!(o.bounds.size(), Size { w: 1152., h: 720. });
    assert!(resolve(None, &[]).is_none());
}

#[test]
fn a_tiny_work_area_is_the_minimum() {
    let tiny = mon(0., 0., 350., 250., Bar::AutoHide, true, "t");
    let o = resolve(
        Some(&placed(&tiny, 0., 0., 100., 100., false)),
        std::slice::from_ref(&tiny),
    )
    .expect("opens");
    assert_eq!(o.bounds, Rect::new(0., 0., 350., 250.));
}

#[test]
fn non_finite_saved_values_still_open_on_screen() {
    let m = mon(0., 0., 1920., 1080., Bar::Bottom, true, "p");
    let mut saved = placed(&m, f32::NAN, f32::INFINITY, f32::NAN, 600., false);
    saved.monitor_bounds = m.bounds;
    let o = resolve(Some(&saved), std::slice::from_ref(&m)).expect("opens");
    assert!(m.work_area.contains_rect(&o.bounds, 0.01));
}

#[test]
fn one_primary_is_enforced() {
    let a = mon(0., 0., 100., 100., Bar::AutoHide, false, "a");
    let b = mon(100., 0., 100., 100., Bar::AutoHide, true, "b");
    assert_eq!(primary_index(&[a.clone(), b.clone()]), 1);
    assert_eq!(primary_index(std::slice::from_ref(&a)), 0);
    assert_eq!(monitor_at(&[a, b], Point { x: 150., y: 50. }), Some(1));
}

#[test]
fn capture_keeps_the_maximized_flag_through_full_screen_and_ignores_minimized() {
    let m = mon(-1920., 0., 1920., 1080., Bar::Bottom, false, "l");
    let b = Rect::new(-1800., 100., 1000., 700.);
    let max = capture(Snapshot::Maximized(b), &m, None).expect("captured");
    assert!(max.maximized);
    assert_eq!(max.offset, Point { x: 120., y: 100. });
    let full = capture(Snapshot::Fullscreen(b), &m, Some(&max)).expect("captured");
    assert!(full.maximized, "full screen remembers the state before it");
    let full = capture(Snapshot::Fullscreen(b), &m, None).expect("captured");
    assert!(!full.maximized);
    assert!(capture(Snapshot::Minimized, &m, Some(&max)).is_none());
    assert!(
        capture(
            Snapshot::Windowed(Rect::new(0., 0., f32::NAN, 1.)),
            &m,
            None
        )
        .is_none()
    );
    // A capture resolves back to the same place.
    let win = capture(Snapshot::Windowed(b), &m, None).expect("captured");
    let o = resolve(Some(&win), std::slice::from_ref(&m)).expect("opens");
    assert_eq!(o.bounds, b);
}

#[test]
fn cascade_steps_and_wraps_at_the_work_area_edge() {
    let work = Rect::new(-1920., 0., 1920., 1040.);
    let next = cascade(Rect::new(-1900., 20., 1000., 700.), &work);
    assert_eq!(next, Rect::new(-1875., 45., 1000., 700.));
    let wrapped = cascade(Rect::new(-1000., 330., 1000., 700.), &work);
    assert_eq!(wrapped, Rect::new(-1920., 0., 1000., 700.));
    let huge = cascade(Rect::new(0., 0., 5000., 5000.), &work);
    assert!(work.contains_rect(&huge, 0.01));
}

#[test]
fn torn_off_windows_fit_on_the_cursor_monitor() {
    let work = Rect::new(-1080., -400., 1080., 1880.);
    let r = torn_off(
        Point { x: -100., y: 1400. },
        Size { w: 1400., h: 900. },
        &work,
    );
    assert!(work.contains_rect(&r, 0.01));
    assert_eq!(r.w, 1080.);
    let r = fit(Rect::new(-500., -300., 400., 300.), &work);
    assert_eq!(r.origin(), Point { x: -500., y: -300. });
}

// ----- layout ------------------------------------------------------------------------------

fn pane(id: u64) -> CardRef {
    CardRef::Terminal {
        pane: PaneRef {
            host: "vps".into(),
            lineage: "a1".into(),
            id,
            instance: None,
            name: format!("s{id}"),
            created_ms: 1,
            focused: false,
        },
    }
}

fn split(axis: Axis, children: Vec<(f32, LayoutNode)>) -> LayoutNode {
    Node::Split {
        axis,
        children: children
            .into_iter()
            .map(|(size, node)| Child { size, node })
            .collect(),
    }
}

#[test]
fn a_single_child_split_collapses_and_bad_sizes_share_equally() {
    let tree = split(Axis::Row, vec![(0.7, Node::Card(pane(1)))]);
    assert_eq!(tree.load_rules(), Some(Node::Card(pane(1))));
    let tree = split(
        Axis::Row,
        vec![
            (f32::NAN, Node::Card(pane(1))),
            (-1., Node::Card(pane(2))),
            (0., Node::Card(pane(3))),
        ],
    );
    let Some(Node::Split { children, .. }) = tree.load_rules() else {
        panic!("still a split")
    };
    for c in &children {
        assert!((c.size - 1. / 3.).abs() < 1e-6);
    }
}

#[test]
fn removal_keeps_weights_proportional() {
    let tree = split(
        Axis::Column,
        vec![
            (0.5, Node::Card(pane(1))),
            (0.25, Node::Card(pane(2))),
            (0.25, Node::Card(pane(3))),
        ],
    );
    let Some(Node::Split { children, .. }) = tree.filter_map(&mut |c| match &c {
        CardRef::Terminal { pane } if pane.id == 3 => None,
        _ => Some(c),
    }) else {
        panic!("still a split")
    };
    assert!((children[0].size - 2. / 3.).abs() < 1e-6);
    assert!((children[1].size - 1. / 3.).abs() < 1e-6);
}

#[test]
fn depth_nine_is_flattened_and_forty_leaves_are_cut_to_32() {
    let mut deep = Node::Card(pane(0));
    for i in 1..=9 {
        deep = split(Axis::Row, vec![(1., deep), (1., Node::Card(pane(i)))]);
    }
    let limited = deep.load_rules().expect("kept");
    fn depth(n: &LayoutNode) -> usize {
        match n {
            Node::Split { children, .. } => {
                1 + children.iter().map(|c| depth(&c.node)).max().unwrap_or(0)
            }
            _ => 0,
        }
    }
    assert!(depth(&limited) <= super::layout::MAX_DEPTH);
    assert_eq!(limited.leaf_count(), 10);
    let wide = split(
        Axis::Row,
        (0..40).map(|i| (1., Node::Card(pane(i)))).collect(),
    );
    assert_eq!(wide.load_rules().expect("kept").leaf_count(), MAX_LEAVES);
}

fn editor(files: Vec<String>, active: u32) -> CardRef {
    CardRef::Editor {
        host: "vps".into(),
        files,
        active,
        pinned: vec![],
        recent: vec![],
        set: None,
        sets: vec![],
    }
}

#[test]
fn editor_cards_keep_64_files_and_a_valid_active_tab() {
    let card = editor((0..70).map(|i| format!("/f{i}")).collect(), 99);
    let Some(Node::Card(CardRef::Editor { files, active, .. })) = Node::Card(card).load_rules()
    else {
        panic!("kept")
    };
    assert_eq!((files.len(), active), (64, 0));
    assert_eq!(Node::Card(editor(vec![], 0)).load_rules(), None);
}

#[test]
fn an_editor_record_from_before_spec_024_still_loads() {
    let old = r#"{"editor":{"host":"vps","files":["/r/a.rs","/r/b.rs"],"active":1}}"#;
    let card: CardRef = serde_json::from_str(old).expect("loads");
    assert_eq!(
        card,
        editor(vec!["/r/a.rs".into(), "/r/b.rs".into()], 1),
        "no pins, recency or sets"
    );
    let text = serde_json::to_string(&card).expect("serialises");
    assert_eq!(text, old, "empty spec 024 fields are not written");
}

#[test]
fn editor_tab_state_round_trips_and_dangling_indices_go() {
    use crate::editor::tabs::{SetKey, TabStash};
    let key = |root: &str, branch: &str| SetKey {
        host: "vps".into(),
        root: root.into(),
        branch: Some(branch.into()),
    };
    let card = CardRef::Editor {
        host: "vps".into(),
        files: vec!["/r/a.rs".into(), String::new(), "/r/b.rs".into()],
        active: 2,
        pinned: vec![0, 7, 0],
        recent: vec![2, 1, 0, 9],
        set: Some(key("/r", "main")),
        sets: vec![
            TabStash {
                key: key("/r", "main"),
                files: vec!["/r/stale.rs".into()],
                pinned: vec![],
                recent: vec![],
                active: 0,
            },
            TabStash {
                key: key("/r.worktrees/x", "x"),
                files: vec!["/r.worktrees/x/c.rs".into()],
                pinned: vec![3],
                recent: vec![0],
                active: 5,
            },
        ],
    };
    let text = serde_json::to_string(&card).expect("serialises");
    let back: CardRef = serde_json::from_str(&text).expect("loads");
    assert_eq!(back, card, "round trip");
    let Some(Node::Card(CardRef::Editor {
        files,
        active,
        pinned,
        recent,
        sets,
        ..
    })) = Node::Card(back).load_rules()
    else {
        panic!("kept")
    };
    assert_eq!(files, vec!["/r/a.rs".to_owned(), "/r/b.rs".to_owned()]);
    assert_eq!(active, 1, "follows /r/b.rs past the dropped empty path");
    assert_eq!(pinned, vec![0], "out of range and repeated pins go");
    assert_eq!(recent, vec![1, 0]);
    assert_eq!(sets.len(), 1, "a stash of the shown set goes");
    assert_eq!((sets[0].pinned.clone(), sets[0].active), (vec![], 0));
    let only_stashes = CardRef::Editor {
        host: "vps".into(),
        files: vec![],
        active: 0,
        pinned: vec![],
        recent: vec![],
        set: Some(key("/r", "main")),
        sets,
    };
    assert!(
        Node::Card(only_stashes).load_rules().is_some(),
        "a card with only stashed sets is kept"
    );
}

#[test]
fn tab_groups_shrink_to_cards_and_keep_their_active_tab() {
    let tabs: LayoutNode = Node::Tabs {
        cards: vec![pane(1), pane(2), pane(3)],
        active: 2,
    };
    let kept = tabs.clone().filter_map(&mut |c| match &c {
        CardRef::Terminal { pane } if pane.id == 1 => None,
        _ => Some(c),
    });
    assert_eq!(
        kept,
        Some(Node::Tabs {
            cards: vec![pane(2), pane(3)],
            active: 1
        })
    );
    let one = tabs.filter_map(&mut |c| match &c {
        CardRef::Terminal { pane } if pane.id == 2 => Some(c),
        _ => None,
    });
    assert_eq!(one, Some(Node::Card(pane(2))));
}

#[test]
fn a_cards_group_is_its_smallest_split() {
    // row[ 1, column[ 2, 3 ], tabs[4, 5] ]
    let tree: Node<u32> = Node::Split {
        axis: Axis::Row,
        children: vec![
            Child {
                size: 1.,
                node: Node::Card(1),
            },
            Child {
                size: 1.,
                node: Node::Split {
                    axis: Axis::Column,
                    children: vec![
                        Child {
                            size: 1.,
                            node: Node::Card(2),
                        },
                        Child {
                            size: 1.,
                            node: Node::Card(3),
                        },
                    ],
                },
            },
            Child {
                size: 1.,
                node: Node::Tabs {
                    cards: vec![4, 5],
                    active: 0,
                },
            },
        ],
    };
    let leaves =
        |n: Option<&Node<u32>>| n.map(|n| n.leaves().into_iter().copied().collect::<Vec<_>>());
    assert_eq!(leaves(tree.group_of(0)), Some(vec![1, 2, 3, 4, 5]));
    assert_eq!(leaves(tree.group_of(2)), Some(vec![2, 3]));
    assert_eq!(leaves(tree.group_of(4)), Some(vec![1, 2, 3, 4, 5]));
    assert_eq!(tree.group_of(5), None);
    assert_eq!(leaves(Node::Card(7).group_of(0)), Some(vec![7]));
    assert_eq!(tree.position(|l| *l == 4), Some(3));
}

// ----- state file --------------------------------------------------------------------------

const EXAMPLE: &str = r#"{
  "version": 1,
  "windows": [
    {
      "id": 8812734512,
      "placement": {
        "monitor_uuid": "6f1c2c43-2c5e-5e39-9a7e-2b8f1f0a4d11",
        "monitor_bounds": { "x": 1707.0, "y": 0.0, "w": 2560.0, "h": 1440.0 },
        "offset": { "x": 120.0, "y": 80.0 },
        "size": { "w": 1600.0, "h": 1000.0 },
        "maximized": false
      },
      "focus_mode": false,
      "sidebar": { "width": 300, "collapsed": false },
      "explorer": {
        "visible": true,
        "side": { "width": 280, "collapsed": false },
        "host": "vps",
        "root": "/home/me/divider",
        "mode": "files"
      },
      "layout": {
        "split": {
          "axis": "row",
          "children": [
            { "size": 0.6, "node": { "card": { "terminal": { "pane": {
              "host": "vps", "lineage": "a1b2", "id": 12, "instance": "i-77",
              "name": "claude", "created_ms": 1764990000000 } } } } },
            { "size": 0.4, "node": { "card": { "editor": {
              "host": "vps", "files": ["/home/me/divider/Cargo.toml"], "active": 0 } } } }
          ]
        }
      },
      "focused": 0
    }
  ],
  "quake": {
    "height": 0.5,
    "window": { "id": 99, "placement": null, "focus_mode": false,
                "sidebar": { "width": 300, "collapsed": false },
                "explorer": { "visible": false, "side": { "width": 280, "collapsed": false },
                              "host": null, "root": null, "mode": "files" },
                "layout": null, "focused": null }
  }
}"#;

#[test]
fn the_storage_example_round_trips() {
    let file = WindowsFile::parse(EXAMPLE).expect("the contract's example parses");
    assert_eq!(file.windows.len(), 1);
    let w = &file.windows[0];
    assert_eq!(w.id, 8_812_734_512);
    assert_eq!(w.explorer.host.as_deref(), Some("vps"));
    assert_eq!(w.layout.as_ref().map(Node::leaf_count), Some(2));
    assert_eq!(file.quake.as_ref().map(|q| q.window.id), Some(99));
    let text = serde_json::to_string(&file).expect("serialises");
    assert_eq!(WindowsFile::parse(&text), Some(file));
}

#[test]
fn garbage_newer_versions_and_missing_versions_are_ignored() {
    assert_eq!(WindowsFile::parse("not json"), None);
    assert_eq!(WindowsFile::parse(r#"{"version": 2, "windows": []}"#), None);
    assert_eq!(WindowsFile::parse(r#"{"windows": []}"#), None);
    let file =
        WindowsFile::parse(r#"{"version": 1, "future": true, "windows": [{"id": 3, "x": 1}]}"#)
            .expect("unknown fields are ignored");
    assert_eq!(file.windows[0].sidebar, PanelSide::sidebar());
    assert_eq!(file.windows[0].explorer.mode, ExplorerMode::Files);
}

#[test]
fn duplicates_extra_windows_and_out_of_range_values_are_fixed() {
    let mut records: Vec<WindowRecord> = (0..20).map(WindowRecord::new).collect();
    records.insert(1, WindowRecord::new(0));
    records[0].sidebar.width = 5000;
    records[0].explorer.side.width = 10;
    records[0].explorer.mode = ExplorerMode::Changes;
    records[0].focused = Some(7);
    records[0].layout = Some(Node::Card(pane(1)));
    let mut quake = WindowRecord::new(77);
    quake.placement = records[0].placement.clone();
    let file = WindowsFile {
        version: 1,
        windows: records,
        quake: Some(QuakeRecord {
            height: 3.,
            window: quake,
        }),
    };
    let text = serde_json::to_string(&file).expect("serialises");
    let file = WindowsFile::parse(&text).expect("parses");
    assert_eq!(file.windows.len(), 16);
    assert_eq!(file.windows[1].id, 1, "the duplicate id 0 is dropped");
    let w = &file.windows[0];
    assert_eq!((w.sidebar.width, w.explorer.side.width), (480, 200));
    assert_eq!(w.explorer.mode, ExplorerMode::Changes);
    assert_eq!(w.focused, Some(0), "out of range → first card");
    assert_eq!(file.quake.map(|q| q.height), Some(0.9));
    let text = r#"{"version":1,"windows":[{"id":1,"explorer":{"mode":"telescope"}}]}"#;
    let file = WindowsFile::parse(text).expect("parses");
    assert_eq!(file.windows[0].explorer.mode, ExplorerMode::Files);
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir()
        .join("divider-windowing-tests")
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

#[test]
fn save_and_load_through_the_file() {
    let dir = scratch("save");
    let path = dir.join("sub").join("windows.json");
    assert_eq!(load(&path), None, "missing");
    let mut file = WindowsFile::default();
    file.windows.push(WindowRecord::new(5));
    file.save(&path).expect("saved");
    assert_eq!(load(&path), Some(file));
    std::fs::write(&path, "{").expect("written");
    assert_eq!(load(&path), None, "corrupt");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_lock_has_one_holder() {
    let dir = scratch("lock");
    let path = dir.join("windows.lock");
    let first = WindowLock::acquire(&path).expect("first holder");
    assert!(
        WindowLock::acquire(&path).is_none(),
        "second handle refused"
    );
    drop(first);
    assert!(
        WindowLock::acquire(&path).is_some(),
        "free after the first drops"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn new_ids_are_fresh_and_json_safe() {
    let a = new_id(&[]);
    let b = new_id(&[a]);
    assert_ne!(a, b);
    assert!(a < (1 << 53) && a > 0);
}

// ----- tear-off ----------------------------------------------------------------------------

fn release(inside: bool, hit: Option<u64>, leaves_something: bool) -> Release {
    Release {
        inside_source_viewport: inside,
        hit,
        source: 1,
        leaves_something,
        cursor: Point { x: -200., y: 1000. },
        source_size: Size { w: 1200., h: 800. },
        cursor_work_area: Some(Rect::new(-1920., 0., 1920., 1040.)),
    }
}

#[test]
fn drops_land_where_the_rules_say() {
    assert_eq!(classify_drop(&release(true, None, true)), Landing::InWindow);
    assert_eq!(
        classify_drop(&release(false, Some(2), false)),
        Landing::Window(2)
    );
    assert_eq!(
        classify_drop(&release(false, Some(1), true)),
        Landing::Nothing
    );
    assert_eq!(
        classify_drop(&release(false, None, false)),
        Landing::Nothing
    );
    let Landing::NewWindow(Some(r)) = classify_drop(&release(false, None, true)) else {
        panic!("a new window")
    };
    assert_eq!(
        r,
        Rect::new(-1200., 240., 1200., 800.),
        "clamped at the edge"
    );
    let mut wayland = release(false, None, true);
    wayland.cursor_work_area = None;
    assert_eq!(classify_drop(&wayland), Landing::NewWindow(None));
}

// ----- quake -------------------------------------------------------------------------------

#[test]
fn hotkeys_parse() {
    let k = Hotkey::parse("ctrl-`").expect("default");
    assert_eq!(
        (k.ctrl, k.alt, k.shift, k.win, k.key),
        (true, false, false, false, Key::Char('`'))
    );
    assert_eq!(k.label(), "Ctrl+`");
    let k = Hotkey::parse("win-`").expect("win");
    assert!(k.win && !k.ctrl);
    let k = Hotkey::parse("Ctrl-Alt-F12").expect("f-key");
    assert_eq!((k.ctrl, k.alt, k.key), (true, true, Key::F(12)));
    assert_eq!(virtual_key(k.key), Some(0x7B));
    let k = Hotkey::parse("ctrl-shift-space").expect("named");
    assert_eq!(k.key, Key::Named(Named::Space));
    assert_eq!(Hotkey::parse("ctrl--").map(|k| k.key), Ok(Key::Char('-')));
    for bad in [
        "`",
        "",
        "ctrl-",
        "hyper-`",
        "ctrl-f25",
        "ctrl-nope",
        "shift-alt",
    ] {
        assert!(Hotkey::parse(bad).is_err(), "{bad:?}");
    }
    assert_eq!(Hotkey::from_setting("garbage").key, Key::Char('`'));
}

#[test]
fn only_listed_programs_keep_the_key() {
    let list = vec!["Code.exe".to_owned()];
    assert!(passes_through(
        r"C:\Users\me\AppData\Local\Programs\Microsoft VS Code\Code.exe",
        &list
    ));
    assert!(passes_through("code.EXE", &list));
    assert!(!passes_through(
        r"C:\Program Files\Code - Insiders.exe",
        &list
    ));
    assert!(!passes_through(r"C:\Windows\explorer.exe", &list));
    assert!(!passes_through("", &list));
    assert!(passes_through(
        "Code.exe",
        &[r"D:\tools\code.exe".to_owned()]
    ));
}

#[test]
fn the_quake_frame_and_reveal() {
    let work = RectPx {
        x: -1920,
        y: 40,
        w: 1920,
        h: 1000,
    };
    assert_eq!(
        quake_frame(work, 0.5),
        RectPx {
            x: -1920,
            y: 40,
            w: 1920,
            h: 500
        }
    );
    assert_eq!(quake_frame(work, 0.05).h, 200);
    assert_eq!(quake_frame(work, f32::NAN).h, 500);
    assert!((height_of(700, 1000) - 0.7).abs() < 1e-6);
    assert!((height_of(990, 1000) - 0.9).abs() < 1e-6);
    assert_eq!(reveal_height(0, 200, 500), 0);
    assert_eq!(reveal_height(100, 200, 500), 250);
    assert_eq!(reveal_height(400, 200, 500), 500);
    assert_eq!(reveal_height(0, 0, 500), 500);
}

#[test]
fn the_quake_toggle() {
    let mut q = QuakeState::default();
    assert_eq!(q.toggle(0, 200, false, 1), Step::Show);
    assert_eq!(q.tick(100, 200, 500), Some((250, false)));
    // A press mid-reveal turns around from the current height.
    assert_eq!(q.toggle(100, 200, true, 1), Step::Reverse);
    assert_eq!(q.tick(150, 200, 500), Some((125, false)));
    assert_eq!(q.tick(200, 200, 500), Some((0, true)));
    assert_eq!(q.visible, Visible::Hidden);
    // Hidden → show on the mouse's monitor; shown elsewhere → brought forward there.
    assert_eq!(q.toggle(300, 200, false, 2), Step::Show);
    assert_eq!(q.tick(600, 200, 500), Some((500, true)));
    assert_eq!(q.toggle(700, 200, false, 2), Step::BringForward);
    assert_eq!(q.toggle(800, 200, true, 3), Step::BringForward);
    assert_eq!(q.monitor, Some(3));
    assert_eq!(q.toggle(900, 200, true, 3), Step::Hide);
    assert!(q.animating());
    q.hidden();
    assert_eq!(q.visible, Visible::Hidden);
    // Animations off: instant.
    let mut q = QuakeState::default();
    assert_eq!(q.toggle(0, 0, false, 1), Step::Show);
    assert_eq!(q.visible, Visible::Shown);
    assert!(!q.animating());
    assert_eq!(q.toggle(1, 0, true, 1), Step::Hide);
    assert_eq!(q.visible, Visible::Hidden);
}

#[cfg(not(windows))]
#[test]
fn there_is_no_global_key_off_windows() {
    let key = Hotkey::parse("ctrl-`").expect("parses");
    assert!(matches!(
        super::hotkey::start(key, vec![]),
        Err(super::hotkey::HotkeyError::Unsupported)
    ));
}
