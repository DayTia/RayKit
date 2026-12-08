use super::*;
use egui::epaint::{ImageData, Primitive, TextureId};
use std::{collections::HashMap, io::Write};
type Tex=(usize,usize,Vec<egui::Color32>);
fn cache(out:&egui::FullOutput, a:&mut HashMap<TextureId,Tex>) {
    for (id,d) in &out.textures_delta.set {
        let [w,h]=d.image.size();
        let pix:Vec<_>=match &d.image{ImageData::Color(c)=>c.pixels.clone(),ImageData::Font(f)=>f.srgba_pixels(None).collect()};
        if let Some([x,y])=d.pos {
            if let Some((aw,_,dst))=a.get_mut(id) {
                for i in 0..h {dst[(y+i)* *aw+x..(y+i)* *aw+x+w].copy_from_slice(&pix[i*w..i*w+w]);}
            }
        } else {a.insert(*id,(w,h,pix));}
    }
}

fn native_frame(ctx: &Context, app: &mut App, w: usize, h: usize, time: f64, events: Vec<egui::Event>, atlas: &mut HashMap<TextureId,Tex>) -> egui::FullOutput {
    let out=ctx.run(RawInput{screen_rect:Some(Rect::from_min_size(Pos2::ZERO,vec2(w as f32,h as f32))),time:Some(time),events,..Default::default()}, |ctx| app.draw(ctx));
    cache(&out,atlas);
    out
}
fn position(shape: &egui::Shape, target: &str) -> Option<Pos2> {
    match shape {
        egui::Shape::Text(t) if t.galley.job.text == target => Some(t.pos+t.galley.size()/2.),
        egui::Shape::Vec(vec) => vec.iter().find_map(|s|position(s,target)),
        _ => None,
    }
}
fn write_frame(ctx: &Context, out: egui::FullOutput, atlas: &HashMap<TextureId,Tex>, w:usize, h:usize, path:&Path) {
    let file = fs::File::create(path).unwrap();
    write_ppm(ctx, out, atlas, w, h, file);
}

fn write_ppm(ctx: &Context, out: egui::FullOutput, atlas: &HashMap<TextureId,Tex>, w:usize, h:usize, mut stream: impl Write) {
    let mut rgb=vec![[22u8,24,31];w*h];
    let cross=|a:egui::Vec2,b:egui::Vec2|a.x*b.y-a.y*b.x;
    for e in ctx.tessellate(out.shapes,1.) {
        let Primitive::Mesh(m)=e.primitive else {continue};let Some((tw,th,t))=atlas.get(&m.texture_id) else {continue};
        for ids in m.indices.chunks_exact(3) {
            let [a,b,c]=[m.vertices[ids[0] as usize],m.vertices[ids[1] as usize],m.vertices[ids[2] as usize]];
            let d=cross(b.pos-a.pos,c.pos-a.pos);if d.abs()<0.00001{continue;}
            let lx=a.pos.x.min(b.pos.x).min(c.pos.x).max(e.clip_rect.min.x).floor().max(0.) as usize;
            let hx=(a.pos.x.max(b.pos.x).max(c.pos.x).min(e.clip_rect.max.x).ceil() as usize).min(w);
            let ly=a.pos.y.min(b.pos.y).min(c.pos.y).max(e.clip_rect.min.y).floor().max(0.) as usize;
            let hy=(a.pos.y.max(b.pos.y).max(c.pos.y).min(e.clip_rect.max.y).ceil() as usize).min(h);
            let [ca,cb,cc]=[a.color.to_array(),b.color.to_array(),c.color.to_array()];
            for y in ly..hy {for x in lx..hx {
                let p=egui::pos2(x as f32+0.5,y as f32+0.5);
                let v=cross(p-a.pos,c.pos-a.pos)/d;let z=cross(b.pos-a.pos,p-a.pos)/d;let u=1.-v-z;
                if u<0.||v<0.||z<0.{continue;}
                let sx=(((a.uv.x*u+b.uv.x*v+c.uv.x*z)* *tw as f32) as usize).min(*tw-1);
                let sy=(((a.uv.y*u+b.uv.y*v+c.uv.y*z)* *th as f32) as usize).min(*th-1);
                let tex=t[sy* *tw+sx].to_array();
                let color:[f32;4]=std::array::from_fn(|j|(ca[j] as f32*u+cb[j] as f32*v+cc[j] as f32*z)*tex[j] as f32/255.);
                let dst=&mut rgb[y*w+x];for j in 0..3{dst[j]=(color[j]+dst[j] as f32*(1.-color[3]/255.)).clamp(0.,255.) as u8;}
            }}
        }
    }
    write!(stream,"P6\n{w} {h}\n255\n").unwrap();
    stream.write_all(rgb.as_flattened()).unwrap();
}

#[test]
fn utility_navigation_and_previews() {
    let output=std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    let ctx=Context::default();
    let mut app=App::new(&ctx);
    let mut atlas=HashMap::new();
    let titles: Vec<_> = GROUPS.iter().flat_map(|g| g.entries.iter().copied()).collect();
    let mut now = 0.;
    for e in &titles {
        app.page = Page::Studio;
        let out = native_frame(&ctx,&mut app,1100,600,now,vec![],&mut atlas);
        let target = out.shapes.iter().find_map(|s| position(&s.shape,e.name)).expect(e.name);
        assert!(target.y < 580.);
        now+=0.25;
        let click=vec![egui::Event::PointerMoved(target), egui::Event::PointerButton{pos:target,button:PointerButton::Primary,pressed:true,modifiers:Modifiers::NONE}, egui::Event::PointerButton{pos:target,button:PointerButton::Primary,pressed:false,modifiers:Modifiers::NONE}];
        native_frame(&ctx,&mut app,1100,600,now,click,&mut atlas);
        assert!(app.page == e.page,"wrong destination for {}",e.name);
        // Drive the last few irregular repaint times for every launch,
        // not just the first frame where the page selection changed.
        for delay in [0.13, 0.33, 0.4976876, 0.4988, 0.4997, 0.52] {
            let frame = native_frame(&ctx,&mut app,1100,600,now+delay,vec![],&mut atlas);
            assert!(!frame.shapes.is_empty(), "no frame for {}", e.name);
            assert!(app.page == e.page, "navigation changed during {}", e.name);
        }
        now+=0.60;
    }
    app.page=Page::Studio;
    let out=native_frame(&ctx,&mut app,1040,540,now,vec![egui::Event::PointerGone],&mut atlas);
    if let Some(p)=&output {write_frame(&ctx,out,&atlas,1040,540,&p.join("RayKit-Utilities-Grid.ppm"));}
    now+=0.25;
    let out=native_frame(&ctx,&mut app,660,470,now,vec![],&mut atlas);
    let locate = |name| out.shapes.iter().rev().find_map(|s| position(&s.shape,name)).unwrap();
    for (left, right) in [
        ("Imaging", "Scene"),
        ("Denoise", "Mesh proxy"),
        ("VRIMG to OpenEXR", "GI Maps"),
        ("Textures & depth", "Optics"),
        ("Tiled OpenEXR", "Lens maps"),
        ("Deep EXR", "Glare filter"),
    ] {
        let (l, r) = (locate(left), locate(right));
        assert!((l.y-r.y).abs() <= 0.5, "mismatched row: {left} {l:?}, {right} {r:?}");
        assert!(l.x < 220. && r.x > 380. && r.y < 449., "item outside grid: {l:?} {r:?}");
    }
    if let Some(p)=&output {write_frame(&ctx,out,&atlas,660,470,&p.join("RayKit-Utilities-Grid-Compact.ppm"));}
    now+=0.25;
    let narrow=native_frame(&ctx,&mut app,510,840,now,vec![],&mut atlas);
    let end=narrow.shapes.iter().rev().find_map(|s|position(&s.shape,"Glare filter")).unwrap();
    assert!(end.x < 150. && (580. .. 825.).contains(&end.y), "narrow layout must stack: {end:?}");
}

#[test]
fn seven_top_tabs_fit_and_open_at_compact_width() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    let mut atlas = HashMap::new();
    let mut time = 1.;
    for (caption, page) in [
        ("Render", Page::Flow(Tool::Render)),
        ("Server", Page::Server),
        ("Utilities", Page::Studio),
        ("Viewer", Page::Viewer),
        ("Profiler", Page::Profiler),
        ("Jobs", Page::Jobs),
        ("Settings", Page::Settings),
    ] {
        for w in [510, 660, 1040] {
            let out = native_frame(&ctx, &mut app, w, 470, time, vec![], &mut atlas);
            let target = out.shapes.iter().rev().find_map(|shape| {
                let Shape::Text(text) = &shape.shape else { return None };
                let bounds = text.visual_bounding_rect();
                (text.galley.text() == caption && bounds.center().y >= 51.
                    && bounds.center().y < 88. && shape.clip_rect.contains_rect(bounds)
                    && bounds.right() <= w as f32 - 8.).then_some(bounds.center())
            }).unwrap_or_else(|| panic!("{caption} missing or clipped at {w}px"));
            time += 0.25;
            if w == 660 {
                let mut events = vec![egui::Event::PointerMoved(target)];
                for pressed in [true, false] {
                    events.push(egui::Event::PointerButton {
                        pos: target, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
                    });
                }
                native_frame(&ctx, &mut app, w, 470, time, events, &mut atlas);
                assert!(app.page == page, "{caption} did not open");
                time += 0.25;
            }
        }
    }
}

#[test]
fn compact_top_nav_keeps_utility_selection_and_running_jobs_indicator() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    app.page = Page::LensMaps;
    let (_tx, events) = mpsc::sync_channel(4);
    app.jobs.push(Record {
        extra: Default::default(),
        id: 73, t: Tool::Render, input: "test.vrscene".into(), output: "test.exr".into(),
        at: Instant::now(), elapsed: None, state: State::Running, logs: VecDeque::new(),
        job: Some(Job { events, cancel: Default::default(), telemetry: Default::default(),
            progress: Default::default(), timing: None }),
        reason: None, vfb_requested: false, frame_queue: None, timing: None,
    });
    let mut atlas = HashMap::new();
    native_frame(&ctx, &mut app, 660, 470, 1., vec![], &mut atlas);
    let out = native_frame(&ctx, &mut app, 660, 470, 1.25, vec![], &mut atlas);
    let nav_text = |label| out.shapes.iter().rev().find_map(|s| match &s.shape {
        Shape::Text(t) if t.galley.text() == label && (52. .. 87.).contains(&t.pos.y) => Some(t.visual_bounding_rect()),
        _ => None,
    }).unwrap();
    let util = nav_text("Utilities");
    let jobs = nav_text("Jobs");
    assert!(out.shapes.iter().any(|s| matches!(&s.shape,
        Shape::Rect(r) if r.fill == SEL && r.rect.contains_rect(util)
    )), "Utilities must remain selected on its tool pages");
    assert!(out.shapes.iter().any(|s| matches!(&s.shape, Shape::LineSegment { points, stroke }
        if stroke.color == ACCENT && (82. .. 91.).contains(&points[0].y)
        && points[1].x < jobs.left() && points[0].x > jobs.left() - 25.
        && points[0].y > jobs.bottom() && ((points[1].x-points[0].x)-6.).abs() < 0.1
    )), "Jobs activity marker must sit under the icon, not on top of its label or glyph");
}

#[test]
fn render_workspace_shows_the_basics_and_expands_diagnostics() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    app.page = Page::Flow(Tool::Render);
    let mut atlas = HashMap::new();
    let output = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    let locate = |out: &egui::FullOutput, name| {
        out.shapes.iter().rev().find_map(|s| {
            let Shape::Text(t) = &s.shape else { return None };
            let bounds = t.visual_bounding_rect();
            (t.galley.text() == name && s.clip_rect.contains_rect(bounds)).then_some(bounds.center())
        })
    };
    let wide = native_frame(&ctx, &mut app, 1920, 1080, 1., vec![], &mut atlas);
    for name in ["Scene & output", "Scene file", "Output file", "Frames",
        "Render overrides", "Scene include folders", "Diagnostics & preview",
        "Resource monitor", "Render activity", "Render frame"] {
        assert!(locate(&wide,name).is_some(), "{name} must be visible in the default layout");
    }
    let settings = locate(&wide, "Diagnostics & preview").unwrap();
    let action = locate(&wide, "Render frame").unwrap();
    assert!(action.y < settings.y, "advanced settings must not block access to the render action");
    assert!(locate(&wide, "Open V-Ray Frame Buffer").is_none(), "advanced options should be closed by default");
    assert!(!app.render_trust);
    if let Some(p) = &output {
        write_frame(&ctx, wide, &atlas, 1920, 1080, &p.join("RayKit-Render-New.ppm"));
    }
    let mut click = vec![egui::Event::PointerMoved(settings)];
    for pressed in [true, false] {
        click.push(egui::Event::PointerButton { pos: settings, button: PointerButton::Primary,
            pressed, modifiers: Modifiers::NONE });
    }
    native_frame(&ctx, &mut app, 1920, 1080, 1.25, click, &mut atlas);
    let expanded = native_frame(&ctx, &mut app, 1920, 1080, 1.55, vec![egui::Event::PointerGone], &mut atlas);
    assert!(locate(&expanded, "Open V-Ray Frame Buffer").is_some(), "disclosure must reveal the existing controls");
    assert!(!app.render_trust && !app.render_vfb);
    if let Some(p) = &output {
        write_frame(&ctx, expanded, &atlas, 1920, 1080, &p.join("RayKit-Render-New-Expanded.ppm"));
    }
    let compact = native_frame(&ctx, &mut app, 660, 470, 2., vec![], &mut atlas);
    for name in ["Scene file", "Output file", "Frames", "Render frame"] {
        assert!(locate(&compact,name).is_some(), "{name} must fit in the minimum window");
    }
    for (points, scale) in [(vec2(1536., 864.), 1.25), (vec2(768., 600.), 1.5)] {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, points)),
            time: Some(3. + f64::from(scale)),
            ..Default::default()
        };
        input.viewports.get_mut(&ViewportId::ROOT).unwrap().native_pixels_per_point = Some(scale);
        let scaled = ctx.run(input, |ctx| app.draw(ctx));
        assert!((scaled.pixels_per_point - scale).abs() < 0.01);
        for name in ["Utilities", "Settings", "Scene file", "Output file", "Render frame"] {
            assert!(locate(&scaled, name).is_some(), "{name} clipped at scale {scale}");
        }
    }
}

#[test]
fn render_frame_modes_switch_from_the_shared_control() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    app.page = Page::Flow(Tool::Render);
    app.scan = None;
    let i = idx(Tool::Render);
    // UI-only fixture; no renderer is launched.
    app.tools[i] = Some(PathBuf::from("preview-only-vray.exe"));
    app.forms[i].source = "D:/Scenes/Studio-light.vrscene".into();
    app.forms[i].out = "D:/Renders/Studio-light.exr".into();
    app.render_trust = true;
    let mut atlas = HashMap::new();
    let output = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    let bounds = |out: &egui::FullOutput, label| {
        out.shapes.iter().find_map(|shape| match &shape.shape {
            Shape::Text(text) if text.galley.text() == label
                && shape.clip_rect.contains_rect(text.visual_bounding_rect()) =>
                Some(text.visual_bounding_rect()),
            _ => None,
        }).unwrap_or_else(|| panic!("{label} should fit without clipping"))
    };
    let initial = native_frame(&ctx, &mut app, 1920, 1080, 1., vec![], &mut atlas);
    let setup = bounds(&initial, "Scene & output");
    let activity = bounds(&initial, "Resource monitor");
    assert!(setup.left() < 80., "Render should align with the window's left gutter");
    assert!((setup.center().y - activity.center().y).abs() < 23., "monitor and setup must start on the same row");
    let summary = bounds(&initial, "CPU, RAM & GPU");
    let right = initial.shapes.iter().filter_map(|shape| match &shape.shape {
        Shape::Text(t) if t.galley.text() == "Hide"
            && shape.clip_rect.contains_rect(t.visual_bounding_rect()) =>
            Some(t.visual_bounding_rect().right()),
        _ => None,
    }).fold(0_f32, f32::max);
    assert!(summary.right() > 1760. && right > 1840. && right < 1920.,
        "the monitor summary and action should use the right side without clipping");
    let single = bounds(&initial, "Single frame");
    let range = bounds(&initial, "Range");
    let list = bounds(&initial, "Custom list");
    assert!(single.right() < range.left() && range.right() < list.left());
    assert!((range.center().y - list.center().y).abs() < 2.);
    let start = bounds(&initial, "Render frame");
    assert!(start.center().x > bounds(&initial, "Ready to render").center().x);
    if let Some(p) = &output {
        write_frame(&ctx, initial, &atlas, 1920, 1080, &p.join("RayKit-Render-Single.ppm"));
    }
    let mut click = |app: &mut App, point, time| {
        let mut events = vec![egui::Event::PointerMoved(point)];
        for pressed in [true, false] {
            events.push(egui::Event::PointerButton {
                pos: point, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
            });
        }
        native_frame(&ctx, app, 1920, 1080, time, events, &mut atlas)
    };
    let ranged = click(&mut app, range.center(), 1.5);
    assert!(app.render_queue.enabled());
    assert_eq!(app.render_queue.frames().unwrap(), (1..=10).collect::<Vec<_>>());
    bounds(&ranged, "First");
    bounds(&ranged, "Last");
    bounds(&ranged, "Step");
    let scene = bounds(&ranged, "D:/Scenes/Studio-light.vrscene");
    let output_path = bounds(&ranged, "D:/Renders/Studio-light.exr");
    assert!((scene.left() - output_path.left()).abs() < 2., "path fields must line up");
    let queue_action = bounds(&ranged, "Start frame queue");
    assert!((start.center().x - queue_action.center().x).abs() < 3.);
    let custom = click(&mut app, list.center(), 2.);
    assert!(app.render_queue.frames().is_err());
    bounds(&custom, "Example: 1, 5, 12");
    let _ = click(&mut app, range.center(), 2.5);
    let ranged = native_frame(&ctx, &mut app, 1920, 1080, 2.8, vec![egui::Event::PointerGone], &mut atlas);
    if let Some(p) = &output {
        write_frame(&ctx, ranged, &atlas, 1920, 1080, &p.join("RayKit-Render-Range.ppm"));
    }
    let compact = native_frame(&ctx, &mut app, 660, 470, 3., vec![], &mut atlas);
    for label in ["Single frame", "Range", "Custom list", "Start frame queue"] {
        bounds(&compact, label);
    }
    assert!(app.jobs.is_empty());
}

#[test]
fn render_input_fields_and_action_states_keep_their_behavior() {
    use crate::ui::render_controls::ACTION_FILL;
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    app.page = Page::Flow(Tool::Render);
    app.scan = None;
    let i = idx(Tool::Render);
    app.tools[i] = Some(PathBuf::from("preview-only-vray.exe"));
    app.forms[i].source = "D:/Scenes/Studio-light.vrscene".into();
    app.forms[i].out = "D:/Renders/Studio-light.exr".into();
    app.render_frame = 42;
    let mut atlas = HashMap::new();
    let output = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);

    let text_center = |out: &egui::FullOutput, caption| out.shapes.iter()
        .find_map(|s| position(&s.shape, caption))
        .unwrap_or_else(|| panic!("Missing {caption}"));
    let action_center = |out: &egui::FullOutput, caption| {
        let pos = text_center(out, caption);
        assert!(out.shapes.iter().any(|s| match &s.shape {
            Shape::Text(t) => t.galley.text() == caption && t.fallback_color == INK,
            _ => false,
        }), "{caption} must keep the same text color");
        assert!(out.shapes.iter().any(|s| match &s.shape {
            Shape::Rect(r) => r.fill == ACTION_FILL && r.rect.contains(pos),
            _ => false,
        }), "{caption} must use the same action button color");
        pos
    };
    let click = |pos| {
        let mut events = vec![egui::Event::PointerMoved(pos)];
        events.extend([true, false].map(|pressed| egui::Event::PointerButton {
            pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
        }));
        events
    };
    let key = |key| egui::Event::Key {
        key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE,
    };

    let blocked = native_frame(&ctx, &mut app, 1920, 1080, 1., vec![], &mut atlas);
    let blocked_button = action_center(&blocked, "Render frame");
    native_frame(&ctx, &mut app, 1920, 1080, 1.2, click(blocked_button), &mut atlas);
    assert!(app.jobs.is_empty());
    let trust = text_center(&blocked, "I trust this scene and its referenced files.");
    let ready = native_frame(&ctx, &mut app, 1920, 1080, 1.4, click(trust), &mut atlas);
    assert!(app.render_trust);
    action_center(&ready, "Render frame");

    let range_mode = text_center(&ready, "Range");
    let queue = native_frame(&ctx, &mut app, 1920, 1080, 1.45, click(range_mode), &mut atlas);
    action_center(&queue, "Start frame queue");
    let single_mode = text_center(&queue, "Single frame");
    let ready = native_frame(&ctx, &mut app, 1920, 1080, 1.50, click(single_mode), &mut atlas);

    let numeric = text_center(&ready, "42");
    native_frame(&ctx, &mut app, 1920, 1080, 1.6, click(numeric), &mut atlas);
    native_frame(&ctx, &mut app, 1920, 1080, 1.8, vec![egui::Event::Text("73".into())], &mut atlas);
    native_frame(&ctx, &mut app, 1920, 1080, 2., vec![key(Key::Enter)], &mut atlas);
    assert_eq!(app.render_frame, 73, "number field must keep direct keyboard entry");

    let (_sender, events) = mpsc::sync_channel(4);
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    app.jobs.push(Record {
        extra: Default::default(),
        id: 801, t: Tool::Render,
        input: "D:/Scenes/Studio-light.vrscene".into(),
        output: "D:/Renders/Studio-light.exr".into(),
        at: Instant::now(), elapsed: None, state: State::Running, logs: VecDeque::new(),
        job: Some(Job { events, cancel: cancel.clone(), telemetry: Default::default(),
            progress: Default::default(), timing: None }),
        reason: None, vfb_requested: false, frame_queue: None, timing: None,
    });
    let running = native_frame(&ctx, &mut app, 1920, 1080, 2.3, vec![egui::Event::PointerGone], &mut atlas);
    let stop = action_center(&running, "Stop render");
    if let Some(p) = &output {
        write_frame(&ctx, running, &atlas, 1920, 1080, &p.join("RayKit-Render-Stop.ppm"));
    }
    native_frame(&ctx, &mut app, 1920, 1080, 2.6, click(stop), &mut atlas);
    assert!(cancel.load(Ordering::Acquire));
    let stopping = native_frame(&ctx, &mut app, 1920, 1080, 2.8, vec![egui::Event::PointerGone], &mut atlas);
    action_center(&stopping, "Stopping…");
    if let Some(p) = &output {
        write_frame(&ctx, stopping, &atlas, 1920, 1080, &p.join("RayKit-Render-Stopping.ppm"));
    }
}

#[test]
fn render_menus_can_be_opened_and_read_in_the_wide_workspace() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    app.page = Page::Flow(Tool::Render);
    app.scan = None;
    let i = idx(Tool::Render);
    app.tools[i] = Some(PathBuf::from("preview-only-vray.exe"));
    app.forms[i].source = "D:/Scenes/Studio-light.vrscene".into();
    app.forms[i].out = "D:/Renders/Studio-light.exr".into();
    app.render_trust = true;
    let mut atlas = HashMap::new();
    let output = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    let mut now = 1.;
    let mut view = native_frame(&ctx, &mut app, 1920, 1080, now, vec![], &mut atlas);
    let visible = |out: &egui::FullOutput, title| {
        out.shapes.iter().find_map(|shape| match &shape.shape {
            Shape::Text(t) if t.galley.text() == title && shape.clip_rect.contains_rect(t.visual_bounding_rect())
                => Some(t.visual_bounding_rect().center()),
            _ => None,
        }).unwrap_or_else(|| panic!("{title} should fit without clipping"))
    };
    let mut click = |app: &mut App, atlas: &mut HashMap<TextureId, Tex>, view: &mut egui::FullOutput, title| {
        let pos = visible(view, title);
        let mut events = vec![egui::Event::PointerMoved(pos)];
        events.extend([true, false].map(|pressed| egui::Event::PointerButton {
            pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
        }));
        now += 0.2;
        native_frame(&ctx, app, 1920, 1080, now, events, atlas);
        now += 0.25;
        *view = native_frame(&ctx, app, 1920, 1080, now, vec![egui::Event::PointerGone], atlas);
    };

    if let Some(p) = &output {
        write_frame(&ctx, view.clone(), &atlas, 1920, 1080, &p.join("RayKit-Render-Menu-Closed.ppm"));
    }
    click(&mut app, &mut atlas, &mut view, "Render overrides");
    visible(&view, "Custom resolution");
    click(&mut app, &mut atlas, &mut view, "CPU");
    click(&mut app, &mut atlas, &mut view, "Sampling & denoising");
    visible(&view, "In-render denoiser");
    if let Some(p) = &output {
        write_frame(&ctx, view.clone(), &atlas, 1920, 1080, &p.join("RayKit-Render-Menu-Overrides.ppm"));
    }

    click(&mut app, &mut atlas, &mut view, "Sampling & denoising");
    click(&mut app, &mut atlas, &mut view, "Asset folder remaps");
    visible(&view, "Add remap");
    visible(&view, "Original folder");
    if let Some(p) = &output {
        write_frame(&ctx, view.clone(), &atlas, 1920, 1080, &p.join("RayKit-Render-Menu-Remaps.ppm"));
    }

    click(&mut app, &mut atlas, &mut view, "Render overrides");
    click(&mut app, &mut atlas, &mut view, "Scene include folders");
    click(&mut app, &mut atlas, &mut view, "Diagnostics & preview");
    for caption in ["Add folder", "Detailed timing", "Open V-Ray Frame Buffer", "VRAM"] {
        visible(&view, caption);
    }
    assert!(app.jobs.is_empty() && !app.render_vfb);
    if let Some(p) = &output {
        write_frame(&ctx, view, &atlas, 1920, 1080, &p.join("RayKit-Render-Menu-Diagnostics.ppm"));
    }
}

#[test]
fn camera_field_uses_scene_default_and_keeps_direct_text_entry() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    app.page = Page::Flow(Tool::Render);
    let mut atlas = HashMap::new();
    let output = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    let locate = |out: &egui::FullOutput, caption| {
        out.shapes.iter().find_map(|shape| position(&shape.shape, caption)).unwrap_or_else(|| panic!("missing {caption}"))
    };
    let click = |p| {
        let mut events = vec![egui::Event::PointerMoved(p)];
        events.extend([true, false].map(|pressed| egui::Event::PointerButton {
            pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
        }));
        events
    };
    let first = native_frame(&ctx, &mut app, 1920, 1080, 1., vec![], &mut atlas);
    let opened = native_frame(&ctx, &mut app, 1920, 1080, 1.2,
        click(locate(&first, "Render overrides")), &mut atlas);
    let assert_centered = |out: &egui::FullOutput, caption| {
        let text = out.shapes.iter().find_map(|shape| match &shape.shape {
            Shape::Text(t) if t.galley.text() == caption => Some(t.visual_bounding_rect()),
            _ => None,
        }).expect("camera text must be visible");
        let field = out.shapes.iter().find_map(|shape| match &shape.shape {
            Shape::Rect(r) if r.rect.contains(text.center())
                && (r.rect.height() - 32.).abs() < 2.
                && (r.rect.width() - 280.).abs() < 2. => Some(r.rect),
            _ => None,
        }).expect("camera field must have the standard height");
        assert!(
            (field.center().y - text.center().y).abs() <= 2.,
            "{caption} not centered in camera field: {text:?} vs {field:?}"
        );
    };
    let placeholder = locate(&opened, "Use scene camera");
    assert_eq!(app.render_options.camera().unwrap(), None);
    assert_centered(&opened, "Use scene camera");
    let _ = native_frame(&ctx, &mut app, 1920, 1080, 1.4, click(placeholder), &mut atlas);
    let name = "Studio_Camera_02";
    let typed = native_frame(&ctx, &mut app, 1920, 1080, 1.6,
        vec![egui::Event::Text(name.into()), egui::Event::PointerGone], &mut atlas);
    assert_eq!(app.render_options.camera().unwrap(), core::CameraName::parse(name).unwrap());
    assert_centered(&typed, name);
    assert!(app.jobs.is_empty());
    if let Some(path) = output {
        write_frame(&ctx, opened, &atlas, 1920, 1080, &path.join("RayKit-Camera-Scene.ppm"));
        write_frame(&ctx, typed, &atlas, 1920, 1080, &path.join("RayKit-Camera-Override.ppm"));
    }
}

#[test]
fn server_workbench_shares_render_layout_and_controls() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    app.scan = None;
    // A synthetic path lights up the Start control. The test never starts V-Ray.
    app.tools[idx(Tool::Render)] = Some("preview-only-vray.exe".into());
    let mut atlas = HashMap::new();
    let output = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    let locate = |out: &egui::FullOutput, caption: &str, top_only: bool| {
        out.shapes.iter().find_map(|shape| match &shape.shape {
            Shape::Text(t) if t.galley.text() == caption => {
                let r = t.visual_bounding_rect();
                ((!top_only || r.center().y < 96.) && shape.clip_rect.contains_rect(r)).then_some(r.center())
            }
            _ => None,
        })
    };
    let click = |p| {
        let mut events = vec![egui::Event::PointerMoved(p)];
        events.extend([true, false].map(|pressed| egui::Event::PointerButton {
            pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
        }));
        events
    };

    let initial = native_frame(&ctx, &mut app, 1920, 1080, 1., vec![], &mut atlas);
    let server_tab = locate(&initial, "Server", true).unwrap();
    native_frame(&ctx, &mut app, 1920, 1080, 1.2, click(server_tab), &mut atlas);
    assert!(app.page == Page::Server);
    let wide = native_frame(&ctx, &mut app, 1920, 1080, 1.6, vec![egui::Event::PointerGone], &mut atlas);
    let setup = locate(&wide, "Connection", false).unwrap();
    let transcript = locate(&wide, "Server transcript", false).unwrap();
    assert!(setup.x < 160. && transcript.x > 1125. && (setup.y - transcript.y).abs() < 3.);
    for caption in ["TCP port for next start", "Start", "Stop", "Restart", "Launch behavior", "Server activity"] {
        assert!(locate(&wide, caption, false).is_some(), "missing {caption}");
    }
    assert!(locate(&wide, "Auto-close when idle", false).is_none());
    let behavior = locate(&wide, "Launch behavior", false).unwrap();
    let activity = locate(&wide, "Server activity", false).unwrap();
    if let Some(p) = &output {
        write_frame(&ctx, wide, &atlas, 1920, 1080, &p.join("RayKit-Server-Workbench.ppm"));
    }

    native_frame(&ctx, &mut app, 1920, 1080, 1.8, click(behavior), &mut atlas);
    native_frame(&ctx, &mut app, 1920, 1080, 2.1, click(activity), &mut atlas);
    let expanded = native_frame(&ctx, &mut app, 1920, 1080, 2.5, vec![egui::Event::PointerGone], &mut atlas);
    for caption in ["Restart after an unexpected exit", "Auto-close when idle", "Last confirmed activity"] {
        assert!(locate(&expanded, caption, false).is_some(), "missing {caption}");
    }
    if let Some(p) = &output {
        write_frame(&ctx, expanded, &atlas, 1920, 1080, &p.join("RayKit-Server-Expanded.ppm"));
    }

    let compact = native_frame(&ctx, &mut app, 660, 470, 3., vec![], &mut atlas);
    for caption in ["TCP port for next start", "Start", "Stop", "Restart", "Server stopped", "Launch behavior"] {
        assert!(locate(&compact, caption, false).is_some(), "missing compact {caption}");
    }
    if let Some(p) = &output {
        write_frame(&ctx, compact, &atlas, 660, 470, &p.join("RayKit-Server-Compact.ppm"));
    }
    assert!(!app.server.active());
}

#[test]
fn utility_grid_starts_at_top_and_stays_scrollable() {
    let output = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    for (w, h, name) in [
        (1440, 810, "RayKit-Utilities-Scaled"),
        (1440, 470, "RayKit-Utilities-Short-Wide"),
        (660, 470, "RayKit-Utilities-Centered-Compact"),
        (510, 470, "RayKit-Utilities-Centered-Narrow"),
    ] {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        let mut atlas = HashMap::new();
        app.page = Page::Studio;
        native_frame(&ctx, &mut app, w, h, 0., vec![], &mut atlas);
        let out = native_frame(&ctx, &mut app, w, h, 0.25, vec![], &mut atlas);
        let title = out.shapes.iter().rev().find_map(|s| position(&s.shape, "Utilities")).unwrap();
        if w == 1440 {
            let (row_height, _title_height, grid_width) = if h == 810 {
                (63., 55., 1260.)
            } else {
                (43., 44., 1016.)
            };
            let (min, max, top, _bottom) = out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if (r.rect.height() - row_height).abs() <= 0.5 && r.rect.top() > 120. => Some(r.rect),
                _ => None,
            }).fold((f32::MAX, f32::MIN, f32::MAX, f32::MIN), |(l, r, t, b), rect|
                (l.min(rect.left()), r.max(rect.right()), t.min(rect.top()), b.max(rect.bottom())));
            assert!((min + max - w as f32).abs() <= 2., "utility grid not centered horizontally: {min} {max}");
            assert!((max - min - grid_width).abs() <= 2., "unexpected grid width at {w}×{h}");
            assert!(top > title.y, "title should be above entries");
            assert!(title.y < 151., "utility title too far down: {title:?}");
        } else if w == 510 {
            assert!(title.y < 151., "non-fitting library should be at the top: {title:?}");
            let scroll = vec![
                egui::Event::PointerMoved(pos2(200., 300.)),
                egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0., -900.), modifiers: Modifiers::NONE },
            ];
            native_frame(&ctx, &mut app, w, h, 0.3, scroll, &mut atlas);
            let moved = native_frame(&ctx, &mut app, w, h, 0.6, vec![], &mut atlas);
            let visible = moved.shapes.iter().any(|s| position(&s.shape, "Glare filter")
                .is_some_and(|center| s.clip_rect.contains(center)));
            assert!(visible, "scrolling should reveal the last entry");
        }
        if let Some(dir) = &output {
            write_frame(&ctx, out, &atlas, w, h, &dir.join(format!("{name}.ppm")));
        }
    }
}

#[test]
fn denoise_redesign_keeps_both_workflows_reachable() {
    let output = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    for (w, h, tag) in [(1440, 1100, "Wide"), (660, 470, "Compact")] {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.page = Page::Flow(Tool::Denoise);
        app.scan = None;
        let mut atlas = HashMap::new();
        native_frame(&ctx, &mut app, w, h, 0., vec![], &mut atlas);
        let owns_title = |out: &egui::FullOutput, caption| {
            out.shapes.iter().rev().find_map(|s| position(&s.shape, caption)
                .filter(|center| s.clip_rect.contains(*center)))
        };
        let out = native_frame(&ctx, &mut app, w, h, 0.25, vec![], &mut atlas);
        if w > 1000 { assert!(owns_title(&out, "Preview").is_some()); }
        if w > 1000 {
            for caption in ["Files", "Denoise frame", "V-Ray controls", "Denoise elements", "Processing mode"] {
                assert!(owns_title(&out, caption).is_some(), "{caption} not visible");
            }
        }
        let before = owns_title(&out, "Preview");
        let Some(pos) = owns_title(&out, "EXR sequence") else { panic!("Missing mode switch") };
        if let Some(dir) = &output {
            write_frame(&ctx, out, &atlas, w, h, &dir.join(format!("RayKit-Denoise-Single-{tag}.ppm")));
        }
        native_frame(&ctx, &mut app, w, h, 0.5, vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
            egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
        ], &mut atlas);
        assert!(app.sequence_mode);
        let out = native_frame(&ctx, &mut app, w, h, 0.75, vec![egui::Event::PointerGone], &mut atlas);
        assert!(owns_title(&out, "Sequence setup").is_some());
        if w > 1000 {
            let preview = owns_title(&out, "Preview").unwrap();
            let previous = before.unwrap();
            assert!((previous - preview).length() < 1., "mode must not move the preview");
            let ruler = owns_title(&out, "No frames loaded").unwrap();
            let setup = owns_title(&out, "Sequence setup").unwrap();
            assert!(preview.x < setup.x && ruler.x < setup.x);
            assert!(ruler.y - preview.y > 450., "timeline must sit below the full preview");
            assert!(owns_title(&out, "Processing mode").unwrap().x > preview.x);
            assert!(owns_title(&out, "Color Management").unwrap().x > preview.x);
        }
        if let Some(dir) = &output {
            write_frame(&ctx, out, &atlas, w, h, &dir.join(format!("RayKit-Denoise-Sequence-{tag}.ppm")));
        }
        assert!(app.jobs.is_empty() && app.sequence_job.is_none());
    }
}

fn write_viewer_fixture(tmp: &Path, number: u32) -> PathBuf {
    use exr::prelude::*;
    // A generated EXR test chart, not content from any user's render.
    let channels = SpecificChannels::build().with_channel("R").with_channel("G").with_channel("B")
        .with_channel("Reflection.R").with_channel("Reflection.G").with_channel("Reflection.B")
        .with_pixel_fn(move |Vec2(x, y)| {
            let (x, y) = (x as f32 / 720., y as f32 / 400.);
            let checker = ((x * 14.).floor() as u32 + (y * 8.).floor() as u32) % 2;
            let base = if checker == 0 { 0.026 } else { 0.035 };
            let sky = base + 0.028 * (1. - y);
            let mut rgb = [sky * 0.78, sky * 0.95, sky * 1.20];
            for (cx, cy, rad, tint) in [
                (0.33, 0.54, 0.23, [0.07, 0.45, 0.65]),
                (0.61, 0.58, 0.19, [0.70, 0.20, 0.12]),
                (0.76, 0.65, 0.12, [0.47, 0.30, 0.64]),
            ] {
                let dx = (x - cx) * 1.8 / rad;
                let dy = (y - cy) / rad;
                let q = dx * dx + dy * dy;
                if q < 1. {
                    let z = (1. - q).sqrt();
                    let diffuse = (-0.38 * dx - 0.53 * dy + 0.72 * z).max(0.);
                    let spec = (-0.22 * dx - 0.30 * dy + 0.93 * z).max(0.).powi(21) * 0.55;
                    rgb = tint.map(|c| c * (0.28 + 0.9 * diffuse) + spec);
                }
            }
            (rgb[0], rgb[1], rgb[2], rgb[0] * 0.42, rgb[1] * 0.42, rgb[2] * 0.42)
        });
    let path = tmp.join(format!("sample.{number:04}.exr"));
    Image::from_channels((720, 400), channels).write().non_parallel().to_file(&path).unwrap();
    path
}

#[test]
fn capture_denoise_pair_with_demo_sequence() {
    let Some(dir) = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from) else { return; };
    let tmp = PathBuf::from(format!("RayKit-demo-{}", std::process::id()));
    fs::create_dir(&tmp).unwrap();
    struct Temp(PathBuf);
    impl Drop for Temp { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
    let _temp = Temp(tmp.clone());
    let write_fixture = |number| write_viewer_fixture(&tmp, number);
    let first = write_fixture(1001);
    let middle = write_fixture(1018);
    let ctx = Context::default();
    let mut atlas = HashMap::new();
    let mut app = App::new(&ctx);
    app.scan = None;
    app.page = Page::Flow(Tool::Denoise);
    app.set_source(Tool::Denoise, middle.to_string_lossy().into());
    let started = Instant::now();
    let ready = |out: &egui::FullOutput, label| out.shapes.iter().rev().find_map(|s|
        position(&s.shape, label).filter(|p| s.clip_rect.contains(*p)));
    let wait_frame = |app: &mut App, atlas: &mut HashMap<TextureId, Tex>, label| {
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let out = native_frame(&ctx, app, 1440, 1100, 1. + started.elapsed().as_secs_f64(), vec![], atlas);
            if ready(&out, label).is_some() { break out; }
            assert!(Instant::now() < deadline, "fixture was not shown: {label}");
            thread::sleep(Duration::from_millis(16));
        }
    };
    let single = wait_frame(&mut app, &mut atlas, "Source    sample.1018.exr");
    let single_counter = ready(&single, "1  /  1").expect("single frame keeps the transport");
    assert!(ready(&single, "Detach").is_none(), "detach is an icon, not a label");
    assert!(ready(&single, "Still image").is_none());
    write_frame(&ctx, single, &atlas, 1440, 1100, &dir.join("RayKit-Denoise-Single-Demo.ppm"));
    app.sequence_mode = true;
    app.denoise_sequence.input = first.to_string_lossy().into();
    app.denoise_sequence.count = 48;
    let overview = wait_frame(&mut app, &mut atlas, "Source    sample.1001.exr");
    let start = ready(&overview, "1001").unwrap();
    let end = ready(&overview, "1048").unwrap();
    let target = pos2(egui::lerp(start.x..=end.x, 17. / 47.), start.y + 24.);
    native_frame(&ctx, &mut app, 1440, 1100, 1. + started.elapsed().as_secs_f64(), vec![
        egui::Event::PointerMoved(target),
        egui::Event::PointerButton { pos: target, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        egui::Event::PointerButton { pos: target, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ], &mut atlas);
    let sequence = wait_frame(&mut app, &mut atlas, "Source    sample.1018.exr");
    let seq_counter = ready(&sequence, "1018  /  1048").expect("sequence keeps the transport");
    assert!((seq_counter.y - single_counter.y).abs() < 1., "both modes use the same transport row");
    write_frame(&ctx, sequence, &atlas, 1440, 1100, &dir.join("RayKit-Denoise-Sequence-Demo.ppm"));
    assert!(app.jobs.is_empty() && app.sequence_job.is_none());
}

#[test]
fn one_detached_denoise_window_serves_both_modes() {
    let ctx = Context::default();
    ctx.set_embed_viewports(true);
    let mut app = App::new(&ctx);
    app.scan = None;
    app.denoise.detached = true;
    let draw = |app: &mut App, time, events| ctx.run(RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1060., 760.))), time: Some(time), events,
        ..Default::default()
    }, |ctx| app.denoise_window(ctx));
    let locate = |out: &egui::FullOutput, caption| out.shapes.iter().rev().find_map(|s|
        position(&s.shape, caption).filter(|p| s.clip_rect.contains(*p)));
    draw(&mut app, 0., vec![]);
    let first = draw(&mut app, 0.25, vec![]);
    app.sequence_mode = true;
    let second = draw(&mut app, 0.5, vec![]);
    assert!(app.denoise.detached);
    let a = locate(&first, "Preview").unwrap();
    let b = locate(&second, "Preview").unwrap();
    assert!((a - b).length() < 2., "preview moved when mode changed");
    assert!(locate(&second, "Dock preview").is_none());
    let point = ctx.read_response(super::super::denoise::denoise_viewport_id(true))
        .expect("icon has a keyboard-accessible response").rect.center();
    draw(&mut app, 0.75, vec![
        egui::Event::PointerMoved(point),
        egui::Event::PointerButton { pos: point, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        egui::Event::PointerButton { pos: point, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ]);
    assert!(!app.denoise.detached);
}

#[test]
fn vrimg_export_workbench_keeps_conversion_controls_visible() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    let mut atlas = HashMap::new();
    app.scan = None;
    app.page = Page::Studio;
    let locate = |out: &egui::FullOutput, caption: &str| out.shapes.iter().rev().find_map(|s|
        position(&s.shape, caption).filter(|p| s.clip_rect.contains(*p)));
    let click = |pos| vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ];
    let (w, h) = (1220, 690);
    let tiles = native_frame(&ctx, &mut app, w, h, 0., vec![], &mut atlas);
    let entry = locate(&tiles, "VRIMG to OpenEXR").unwrap();
    native_frame(&ctx, &mut app, w, h, 0.25, click(entry), &mut atlas);
    assert!(app.page == Page::Flow(Tool::Vrimg));
    let out = native_frame(&ctx, &mut app, w, h, 0.80, vec![egui::Event::PointerGone], &mut atlas);
    let files = locate(&out, "Files").unwrap();
    let options = locate(&out, "OpenEXR options").unwrap();
    assert!(options.x > files.x && (options.y - files.y).abs() < 1.);
    let card = |center| out.shapes.iter().find_map(|s| match &s.shape {
        Shape::Rect(r) if r.fill == SIDE && r.rect.contains(center) && r.rect.height() > 150. => Some(r.rect),
        _ => None,
    }).expect("visible card");
    let (left, right) = (card(files), card(options));
    assert!((left.size() - right.size()).length() < 1.0, "the paired cards must be identical: {left:?} {right:?}");
    assert!(right.left() >= left.right() + 15.);
    let action = |caption| {
        let center = locate(&out, caption).unwrap();
        out.shapes.iter().find_map(|s| match &s.shape {
            Shape::Rect(r) if r.rect.contains(center) && (r.rect.height() - 36.).abs() < 0.5 => Some(r.rect),
            _ => None,
        }).expect("visible action background")
    };
    let actions = ["Convert to OpenEXR", "Preview image", "V-Ray installations"].map(action);
    for pair in actions.windows(2) {
        assert!(pair[1].left() >= pair[0].right() + 11. && (pair[0].top() - pair[1].top()).abs() < 0.5);
    }
    assert!(locate(&out, "Preview image").is_some());
    assert!(locate(&out, "Open a source to inspect it here").is_none(), "preview should not occupy export workspace");
    let piz = locate(&out, "PIZ").unwrap();
    native_frame(&ctx, &mut app, w, h, 0.86, click(piz), &mut atlas);
    assert_eq!(app.vrimg_compression, crate::vrimg_export::Compression::Piz);
    let out = native_frame(&ctx, &mut app, w, h, 1., vec![], &mut atlas);
    let half = locate(&out, "16-bit float").unwrap();
    native_frame(&ctx, &mut app, w, h, 1.25, click(half), &mut atlas);
    assert!(app.vrimg_half);
    assert!(app.jobs.is_empty());
    let capture = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    if let Some(dir) = &capture {
        app.vrimg_compression = crate::vrimg_export::Compression::Default;
        app.vrimg_half = false;
        let wide = native_frame(&ctx, &mut app, w, h, 1.5, vec![egui::Event::PointerGone], &mut atlas);
        write_frame(&ctx, wide, &atlas, w, h, &dir.join("RayKit-VRIMG-Export.ppm"));
    }
    let compact = native_frame(&ctx, &mut app, 660, 850, 1.75, vec![], &mut atlas);
    let files = locate(&compact, "Files").unwrap();
    let options = locate(&compact, "OpenEXR options").unwrap();
    assert!((options.x - files.x).abs() < 55. && options.y > files.y);
    for label in ["Source VRIMG", "Output OpenEXR", "Render channels", "Inspect channels", "Convert to OpenEXR"] {
        assert!(locate(&compact, label).is_some(), "missing {label} in compact layout");
    }
    if let Some(dir) = capture {
        write_frame(&ctx, compact, &atlas, 660, 850, &dir.join("RayKit-VRIMG-Narrow.ppm"));
    }
    let narrow = native_frame(&ctx, &mut app, 510, 940, 1.9, vec![], &mut atlas);
    let convert = locate(&narrow, "Convert to OpenEXR").unwrap();
    let preview = locate(&narrow, "Preview image").unwrap();
    let settings = locate(&narrow, "V-Ray installations").unwrap();
    assert!(preview.y - convert.y >= 36. && settings.y - preview.y >= 36.);
    let compact = native_frame(&ctx, &mut app, 660, 850, 1.95, vec![], &mut atlas);
    let back = pos2(37., locate(&compact, "VRIMG to OpenEXR").unwrap().y);
    native_frame(&ctx, &mut app, 660, 850, 2., click(back), &mut atlas);
    assert!(app.page == Page::Studio);
}

#[test]
fn tiled_workbench_keeps_single_and_batch_aligned() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    app.scan = None;
    app.page = Page::Studio;
    let mut atlas = HashMap::new();
    let locate = |out: &egui::FullOutput, caption: &str| out.shapes.iter().rev().find_map(|s|
        position(&s.shape, caption).filter(|p| s.clip_rect.contains(*p)));
    let click = |pos| vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ];
    let base = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    let (w, h) = (1220, 810);
    let shelf = native_frame(&ctx, &mut app, w, h, 0., vec![], &mut atlas);
    let entry = locate(&shelf, "Tiled OpenEXR").unwrap();
    native_frame(&ctx, &mut app, w, h, 0.25, click(entry), &mut atlas);
    assert!(app.page == Page::Flow(Tool::Tiled));
    let card_rects = |out: &egui::FullOutput| {
        ["Files", "Texture encoding"].map(|name| {
            let center = locate(out, name).unwrap();
            out.shapes.iter().find_map(|s| match &s.shape {
                Shape::Rect(r) if r.fill == SIDE && r.rect.contains(center) && r.rect.height() > 160. => Some(r.rect),
                _ => None,
            }).unwrap()
        })
    };
    let single = native_frame(&ctx, &mut app, w, h, 0.80, vec![egui::Event::PointerGone], &mut atlas);
    let [files, encoding] = card_rects(&single);
    let tile_row = locate(&single, "Tile size").unwrap();
    let option = single.shapes.iter().filter_map(|s| position(&s.shape, "Automatic"))
        .min_by(|a,b| (a.y-tile_row.y).abs().total_cmp(&(b.y-tile_row.y).abs())).unwrap();
    assert!((files.size() - encoding.size()).length() < 1. && encoding.left() >= files.right() + 15.,
        "unequal cards: {files:?} {encoding:?}");
    native_frame(&ctx, &mut app, w, h, 0.86, click(option), &mut atlas);
    let options = native_frame(&ctx, &mut app, w, h, 1., vec![], &mut atlas);
    let tile = locate(&options, "128 × 128").expect("tile size menu opens");
    native_frame(&ctx, &mut app, w, h, 1.25, click(tile), &mut atlas);
    assert_eq!(app.forms[idx(Tool::Tiled)].tile, Some(128));
    app.set_source(Tool::Tiled, "albedo.exr".into());
    let single = native_frame(&ctx, &mut app, w, h, 1.5, vec![], &mut atlas);
    let single_output = app.forms[idx(Tool::Tiled)].out.clone();
    let controls = ["Source", "Output", "Convert", "Preview image"].map(|text| locate(&single, text).unwrap());
    let to_batch = locate(&single, "Batch textures").unwrap();
    if let Some(dir) = &base {
        write_frame(&ctx, single, &atlas, w, h, &dir.join("RayKit-Tiled-Single.ppm"));
    }
    native_frame(&ctx, &mut app, w, h, 1.75, click(to_batch), &mut atlas);
    assert_eq!(app.texture_batch.first_input(), Some(Path::new("albedo.exr")));
    assert!(app.texture_batch.accept_drop(&[
        egui::DroppedFile { path: Some(PathBuf::from("roughness.png")), ..Default::default() },
        egui::DroppedFile { path: Some(PathBuf::from("albedo.exr")), ..Default::default() },
    ], false));
    assert_eq!(app.texture_batch.source_summary(), "albedo.exr  +1");
    let batch = native_frame(&ctx, &mut app, w, h, 2., vec![egui::Event::PointerGone], &mut atlas);
    let batch_controls = ["Source", "Output", "Convert", "Preview image"].map(|text| locate(&batch, text).unwrap());
    for (a, b) in controls.into_iter().zip(batch_controls) {
        assert!((a - b).length() < 1., "shared action moved between modes: {a:?} {b:?}");
    }
    assert_eq!(card_rects(&batch), [files, encoding]);
    for caption in ["Source", "Output", "128 × 128", "Conversion queue", "Convert", "albedo.exr", "roughness.png"] {
        assert!(locate(&batch, caption).is_some(), "batch missing {caption}");
    }
    if let Some(dir) = &base {
        write_frame(&ctx, batch, &atlas, w, h, &dir.join("RayKit-Tiled-Batch.ppm"));
    }
    let small = native_frame(&ctx, &mut app, 510, 1050, 2.3, vec![], &mut atlas);
    let [upper, lower] = card_rects(&small);
    assert!((upper.left() - lower.left()).abs() < 1. && lower.top() > upper.bottom());
    for caption in ["Source", "Output", "Compression", "Precision", "Color treatment", "Convert"] {
        assert!(locate(&small, caption).is_some(), "narrow batch missing {caption}");
    }
    let to_single = locate(&small, "Single image").unwrap();
    native_frame(&ctx, &mut app, 510, 1050, 2.55, click(to_single), &mut atlas);
    let small = native_frame(&ctx, &mut app, 510, 1050, 2.8, vec![egui::Event::PointerGone], &mut atlas);
    assert!(locate(&small, "Convert").is_some() && locate(&small, "Source").is_some());
    assert!(locate(&small, "Conversion queue").is_none());
    assert_eq!(app.forms[idx(Tool::Tiled)].source, "albedo.exr");
    assert_eq!(app.forms[idx(Tool::Tiled)].out, single_output);
    assert!(locate(&small, "128 × 128").is_some());
    assert!(app.jobs.is_empty());
}

#[test]
fn deep_exr_uses_aligned_export_controls_and_lossless_codec_menu() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    app.scan = None;
    app.page = Page::Flow(Tool::Deep);
    let mut atlas = HashMap::new();
    let locate = |out: &egui::FullOutput, caption: &str| out.shapes.iter().rev().find_map(|s|
        position(&s.shape, caption).filter(|p| s.clip_rect.contains(*p)));
    let click = |pos| vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ];
    let cards = |out: &egui::FullOutput| ["Files", "Deep EXR options"].map(|name| {
        let center = locate(out, name).unwrap();
        out.shapes.iter().find_map(|shape| match &shape.shape {
            Shape::Rect(r) if r.fill == SIDE && r.rect.contains(center) && r.rect.height() > 130. => Some(r.rect),
            _ => None,
        }).expect("card background")
    });
    let (w, h) = (1220, 675);
    app.set_source(Tool::Deep, "composite.vrst".into());
    assert_eq!(app.forms[idx(Tool::Deep)].out, "composite_deep.exr");
    native_frame(&ctx, &mut app, w, h, 0., vec![], &mut atlas);
    let wide = native_frame(&ctx, &mut app, w, h, 0.25, vec![], &mut atlas);
    let [files, options] = cards(&wide);
    assert!((files.size() - options.size()).length() < 1. && options.left() >= files.right() + 15.,
        "cards should share size and keep their gap: {files:?} {options:?}");
    assert!(locate(&wide, "Convert to Deep EXR").is_some());
    assert!(locate(&wide, "Preview image").is_none());
    let picker = locate(&wide, "ZIPS").unwrap();
    let out = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    if let Some(dir) = &out {
        write_frame(&ctx, wide, &atlas, w, h, &dir.join("RayKit-Deep-EXR-Workspace.ppm"));
    }
    native_frame(&ctx, &mut app, w, h, 0.5, click(picker), &mut atlas);
    let menu = native_frame(&ctx, &mut app, w, h, 0.75, vec![], &mut atlas);
    let rle = locate(&menu, "RLE").expect("RLE option should be visible");
    assert!(locate(&menu, "Uncompressed").is_some());
    if let Some(dir) = &out {
        write_frame(&ctx, menu, &atlas, w, h, &dir.join("RayKit-Deep-EXR-Compression.ppm"));
    }
    native_frame(&ctx, &mut app, w, h, 1., click(rle), &mut atlas);
    assert_eq!(app.deep_compression, crate::deep_exr::Compression::Rle);
    let compact = native_frame(&ctx, &mut app, 660, 470, 1.25, vec![], &mut atlas);
    assert!(locate(&compact, "Convert to Deep EXR").is_some());
    let small = native_frame(&ctx, &mut app, 510, 825, 1.5, vec![], &mut atlas);
    let [upper, lower] = cards(&small);
    assert!(lower.top() > upper.bottom() && (upper.width() - lower.width()).abs() < 1.);
    assert!(locate(&small, "Convert to Deep EXR").is_some());
    assert!(locate(&small, "RLE").is_some());
    assert!(app.jobs.is_empty());
}

#[test]
fn mesh_proxy_toolbar_keeps_controls_and_geometry_together() {
    let ctx = Context::default();
    let mut atlas = HashMap::new();
    let mut app = App::new(&ctx);
    app.scan = None;
    app.page = Page::Flow(Tool::Mesh);
    let folder = std::env::temp_dir().join(format!("raykit-mesh-workbench-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }
    let _clean = Cleanup(folder.clone());
    let model = folder.join("studio-nozzle.obj");
    let profile: [(f32, f32); 15] = [
        (-1.03, 0.62), (-0.98, 0.79), (-0.76, 0.79), (-0.71, 0.60),
        (-0.55, 0.57), (-0.42, 0.73), (-0.30, 0.73), (-0.27, 0.59),
        (0.22, 0.57), (0.52, 0.48), (0.60, 0.65), (0.76, 0.65),
        (0.83, 0.58), (0.83, 0.38), (0.59, 0.38),
    ];
    let mut obj = String::new();
    const SIDES: usize = 24;
    for (y, radius) in profile {
        for n in 0..SIDES {
            let angle = n as f32 * std::f32::consts::TAU / SIDES as f32;
            obj.push_str(&format!("v {} {y} {}\n", radius * angle.cos(), radius * angle.sin()));
        }
    }
    for ring in 0..profile.len() - 1 {
        for n in 0..SIDES {
            let m = (n + 1) % SIDES;
            let index = |r, k| r * SIDES + k + 1;
            obj.push_str(&format!("f {} {} {} {}\n", index(ring, n), index(ring + 1, n),
                index(ring + 1, m), index(ring, m)));
        }
    }
    fs::write(&model, obj).unwrap();
    app.set_source(Tool::Mesh, model.to_string_lossy().into_owned());
    let locate = |out: &egui::FullOutput, caption: &str| out.shapes.iter().rev().find_map(|s|
        position(&s.shape, caption).filter(|p| s.clip_rect.contains(*p)));
    let click = |pos| vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ];
    let (w, h) = (1360, 830);
    let start = Instant::now();
    loop {
        native_frame(&ctx, &mut app, w, h, start.elapsed().as_secs_f64(), vec![], &mut atlas);
        if app.geometry.preview.has_mesh() { break; }
        assert!(start.elapsed() < Duration::from_secs(5), "source mesh did not load");
        thread::sleep(Duration::from_millis(15));
    }
    // The mesh is already loaded from the synthetic fixture. Keep the capture free of temporary paths.
    app.forms[idx(Tool::Mesh)].source = "studio-nozzle.obj".into();
    app.forms[idx(Tool::Mesh)].out = "studio-nozzle.vrmesh".into();
    let out = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    let ready = native_frame(&ctx, &mut app, w, h, 6., vec![], &mut atlas);
    let stats = locate(&ready, "360 vertices  ·  336 faces").expect("stats are visible on the canvas");
    let shaded = locate(&ready, "Shaded").unwrap();
    let canvas = ready.shapes.iter().find_map(|s| match &s.shape {
        Shape::Rect(r) if r.fill == Color32::from_rgb(14, 19, 26) && r.rect.height() > 300. => Some(r.rect),
        _ => None,
    }).unwrap();
    assert!(canvas.contains(stats) && canvas.top() > shaded.y && canvas.bottom() <= h as f32 - 8.);
    assert!(locate(&ready, "Color management · sRGB").is_none());
    assert!(locate(&ready, "Detach").is_none());
    if let Some(dir) = &out {
        write_frame(&ctx, ready, &atlas, w, h, &dir.join("RayKit-Mesh-Proxy-Shaded.ppm"));
    }
    native_frame(&ctx, &mut app, w, h, 6.25, click(shaded), &mut atlas);
    let menu = native_frame(&ctx, &mut app, w, h, 6.5, vec![], &mut atlas);
    let wire = locate(&menu, "Wireframe").unwrap();
    assert!(locate(&menu, "Points").is_some());
    if let Some(dir) = &out {
        write_frame(&ctx, menu, &atlas, w, h, &dir.join("RayKit-Mesh-Proxy-Modes.ppm"));
    }
    native_frame(&ctx, &mut app, w, h, 6.75, click(wire), &mut atlas);
    let narrow = native_frame(&ctx, &mut app, 510, 1050, 7., vec![egui::Event::PointerGone], &mut atlas);
    assert!(locate(&narrow, "Wireframe").is_some());
    assert!(locate(&narrow, "Build proxy").is_some());
    assert!(locate(&narrow, "360 vertices  ·  336 faces").is_some());
    let wide = native_frame(&ctx, &mut app, w, h, 7.25, vec![], &mut atlas);
    let bounds = wide.shapes.iter().find_map(|s| match &s.shape {
        Shape::Rect(r) if r.fill == Color32::from_rgb(14, 19, 26) && r.rect.height() > 300. => Some(r.rect),
        _ => None,
    }).unwrap();
    let before = app.geometry.preview.geometry_zoom();
    native_frame(&ctx, &mut app, w, h, 7.5, vec![
        egui::Event::PointerMoved(bounds.center()),
        egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0., 100.), modifiers: Modifiers::NONE },
    ], &mut atlas);
    assert!(app.geometry.preview.geometry_zoom() > before, "wheel zoom should affect the loaded model");
    assert!(app.jobs.is_empty());
}

#[test]
fn gi_maps_keeps_one_workbench_across_its_three_modes() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    app.scan = None;
    app.page = Page::GiMaps;
    let mut atlas = HashMap::new();
    let (w, h) = (1220, 760);
    let locate = |out: &egui::FullOutput, caption: &str| out.shapes.iter().rev().find_map(|s|
        position(&s.shape, caption).filter(|p| s.clip_rect.contains(*p)));
    let click = |pos| vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ];
    let cards = |out: &egui::FullOutput| ["Files", "Result"].map(|name| {
        let center = locate(out, name).unwrap();
        out.shapes.iter().find_map(|shape| match &shape.shape {
            Shape::Rect(r) if r.fill == SIDE && r.rect.contains(center) && r.rect.height() > 160. => Some(r.rect),
            _ => None,
        }).expect("card background")
    });
    let layout = |out: &egui::FullOutput| ["Source", "Output", "V-Ray installations"].map(|name| locate(out, name).unwrap());
    let out = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    let drop = |name: &str| egui::DroppedFile { path: Some(PathBuf::from(name)), ..Default::default() };
    app.gi_maps.drop_files(&[drop("studio-base.vrmap")], false);
    native_frame(&ctx, &mut app, w, h, 0., vec![], &mut atlas);
    let inspect = native_frame(&ctx, &mut app, w, h, 0.25, vec![], &mut atlas);
    let [files, result] = cards(&inspect);
    assert_eq!(files.size(), result.size());
    assert!(result.left() > files.right() + 15.);
    let shared = layout(&inspect);
    assert!(locate(&inspect, "Inspect map").is_some());
    assert!(locate(&inspect, "Include RGB values").is_none());
    let to_merge = locate(&inspect, "Merge").unwrap();
    if let Some(dir) = &out {
        write_frame(&ctx, inspect, &atlas, w, h, &dir.join("RayKit-GI-Inspect.ppm"));
    }
    native_frame(&ctx, &mut app, w, h, 0.5, click(to_merge), &mut atlas);
    app.gi_maps.drop_files(&[drop("studio-base.vrmap"), drop("studio-fill.vrmap")], false);
    let merge = native_frame(&ctx, &mut app, w, h, 0.75, vec![egui::Event::PointerGone], &mut atlas);
    assert_eq!(cards(&merge), [files, result]);
    assert_eq!(layout(&merge), shared);
    assert!(locate(&merge, "Merge maps").is_some() && locate(&merge, "Selected maps").is_some());
    assert!(locate(&merge, "studio-base.vrmap").is_some() && locate(&merge, "studio-fill.vrmap").is_some());
    let to_export = merge.shapes.iter().filter_map(|s| position(&s.shape, "Export points")).min_by(|a,b| a.y.total_cmp(&b.y)).unwrap();
    if let Some(dir) = &out {
        write_frame(&ctx, merge, &atlas, w, h, &dir.join("RayKit-GI-Merge.ppm"));
    }
    native_frame(&ctx, &mut app, w, h, 1., click(to_export), &mut atlas);
    let export = native_frame(&ctx, &mut app, w, h, 1.25, vec![egui::Event::PointerGone], &mut atlas);
    assert_eq!(cards(&export), [files, result]);
    assert_eq!(layout(&export), shared);
    assert!(locate(&export, "Include RGB values").is_some());
    assert!(locate(&export, "studio-base.vrmap").is_some());
    assert!(locate(&export, "Selected maps").is_none());
    if let Some(dir) = &out {
        write_frame(&ctx, export, &atlas, w, h, &dir.join("RayKit-GI-Export.ppm"));
    }
    let compact = native_frame(&ctx, &mut app, 510, 890, 1.5, vec![], &mut atlas);
    let [files, result] = cards(&compact);
    assert!(result.top() > files.bottom() && files.width() == result.width());
    for expected in ["Source", "Output", "Include RGB values", "V-Ray installations"] {
        assert!(locate(&compact, expected).is_some(), "narrow layout lost {expected}");
    }
    assert!(!app.gi_maps.busy());
}

#[test]
fn gi_finished_output_keeps_copy_and_point_preview_aligned() {
    let output = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    for (state, name) in ["Inspect", "Merge", "Export"].into_iter().enumerate() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        let mut atlas = HashMap::new();
        app.scan = None;
        app.page = Page::GiMaps;
        app.gi_utility = Some(PathBuf::from("demo-map-tool"));
        app.gi_maps.seed_capture_result(state);
        let (w, h) = (1220, if state == 2 { 1080 } else if state == 1 { 760 } else { 660 });
        native_frame(&ctx, &mut app, w, h, 0., vec![], &mut atlas);
        let out = native_frame(&ctx, &mut app, w, h, 0.25, vec![], &mut atlas);
        let visible = |name| out.shapes.iter().any(|s| position(&s.shape, name).is_some_and(|p| s.clip_rect.contains(p)));
        assert!(visible(if state == 0 { "Map inspected" } else { "File created" }));
        assert!(visible(if state == 1 { "17,624" } else { "12,480" }));
        let locate = |out: &egui::FullOutput, caption: &str| out.shapes.iter().rev().find_map(|shape|
            position(&shape.shape, caption).filter(|p| shape.clip_rect.contains(*p)));
        let click = |pos| vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
            egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
        ];
        let mut checks = None;
        if state == 2 {
            assert!(visible("Point preview") && visible("Positions only"));
            assert!(visible("874 / 12,480 samples shown"));
            let file = locate(&out, "studio-lighting.pts").unwrap();
            let copy = locate(&out, "Copy path").unwrap();
            assert!(copy.x > file.x && (copy.y - file.y).abs() < 1.5, "copy and path should share a center line");
            checks = Some((copy, locate(&out, "Top").unwrap()));
        }
        if let Some(dir) = &output { write_frame(&ctx, out, &atlas, w, h, &dir.join(format!("RayKit-GI-Demo-{name}.ppm"))); }
        if let Some((copy, top)) = checks {
            let copied = native_frame(&ctx, &mut app, w, h, 0.5, click(copy), &mut atlas);
            assert!(copied.platform_output.commands.iter().any(
                |command| matches!(command, egui::OutputCommand::CopyText(text) if text == "studio-lighting.pts")));
            native_frame(&ctx, &mut app, w, h, 0.75, click(top), &mut atlas);
            let narrow = native_frame(&ctx, &mut app, 510, 1150, 1.0, vec![egui::Event::PointerGone], &mut atlas);
            assert!(locate(&narrow, "Copy path").is_some() && locate(&narrow, "Point preview").is_some());
        }
    }
}

#[test]
fn lens_maps_viewer_preserves_controls_and_matches_its_workflow() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    let mut atlas = HashMap::new();
    app.scan = None;
    app.page = Page::LensMaps;
    let recipe = crate::core::uv_map::Recipe {
        width: 1280, height: 720, k1: -0.19, k2: 0.07, shift_x: 0.025,
        shift_y: -0.015, clamp: false,
    };
    app.lens_maps.capture_recipe(recipe);
    let locate = |out: &egui::FullOutput, text: &str| out.shapes.iter().rev().find_map(|shape|
        position(&shape.shape, text).filter(|p| shape.clip_rect.contains(*p)));
    let click = |pos| vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ];
    let dir = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    let (w,h) = (1300, 865);
    native_frame(&ctx, &mut app, w, h, 0., vec![], &mut atlas);
    let manual = native_frame(&ctx, &mut app, w, h, 0.25, vec![], &mut atlas);
    for text in ["Radial K1", "Radial K2", "Shift U", "Shift V", "Width", "Height",
        "Clamp UV to image edges", "Save as", "Export UV map", "Gray: output grid   ·   Blue: source samples"]
    {
        assert!(locate(&manual, text).is_some(), "manual workspace lost {text}");
    }
    let chan = locate(&manual, "UV channels").unwrap();
    if let Some(dir) = &dir { write_frame(&ctx, manual, &atlas, w, h, &dir.join("RayKit-Lens-Manual.ppm")); }
    native_frame(&ctx, &mut app, w, h, 0.5, click(chan), &mut atlas);
    let uv = native_frame(&ctx, &mut app, w, h, 0.75, vec![egui::Event::PointerGone], &mut atlas);
    assert!(locate(&uv, "R = U   ·   G = V   ·   Magenta: outside source").is_some());
    let fit = locate(&uv, "Fit from photo").unwrap();
    if let Some(dir) = &dir { write_frame(&ctx, uv, &atlas, w, h, &dir.join("RayKit-Lens-UV-Channels.ppm")); }
    native_frame(&ctx, &mut app, w, h, 1., click(fit), &mut atlas);
    let folder = std::env::temp_dir().join(format!("raykit-lens-preview-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
    let _cleanup = Cleanup(folder.clone());
    let path = folder.join("calibration-grid.png");
    let image = ::image::RgbImage::from_fn(800, 450, |x, y| {
        let xx = x as f32 - 400.;
        let yy = y as f32 - 225.;
        let scale = 1. - 0.00000066 * (xx * xx + yy * yy);
        let u = xx * scale + 400.;
        let v = yy * scale + 225.;
        let line = u.rem_euclid(62.) < 2. || v.rem_euclid(54.) < 2.;
        let level = if line { 185 } else { 27 + (x * 19 / 800) as u8 };
        ::image::Rgb([level, level.saturating_add(11), level.saturating_add(17)])
    });
    image.save(&path).unwrap();
    app.lens_maps.set_reference(&ctx, path);
    let start = Instant::now();
    let ready = loop {
        let out = native_frame(&ctx, &mut app, w, h, 1.25 + start.elapsed().as_secs_f64(), vec![], &mut atlas);
        if app.lens_maps.capture_reference_loaded() { break out; }
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(15));
    };
    for text in ["Reference photo", "Choose photo", "Mark straight edges", "Add guide", "Undo", "Clear", "Estimate K1", "Apply to map"] {
        assert!(locate(&ready, text).is_some(), "fit workspace lost {text}");
    }
    let photo = ready.shapes.iter().find_map(|s| match &s.shape {
        Shape::Mesh(m) if m.texture_id != TextureId::default() && m.calc_bounds().width() > 300.
            && m.calc_bounds().height() > 120. => Some(m.calc_bounds()),
        _ => None,
    });
    {
        let bounds = photo.expect("reference image should be visibly painted");
        assert!((bounds.width() / bounds.height() - 800. / 450.).abs() < 0.01);
        for (i, u) in [0.28, 0.45, 0.63].into_iter().enumerate() {
            let pos = pos2(bounds.left() + u * bounds.width(), bounds.top() + 0.27 * bounds.height());
            native_frame(&ctx, &mut app, w, h, 7. + i as f64 * 0.25, click(pos), &mut atlas);
        }
    }
    let fit = native_frame(&ctx, &mut app, w, h, 8., vec![egui::Event::PointerGone], &mut atlas);
    let back = locate(&fit, "Manual map").unwrap();
    if let Some(dir) = &dir { write_frame(&ctx, fit, &atlas, w, h, &dir.join("RayKit-Lens-Fit.ppm")); }
    native_frame(&ctx, &mut app, w, h, 8.25, click(back), &mut atlas);
    assert_eq!(app.lens_maps.capture_recipe_current(), recipe, "toggling or previewing must not change the map");
    let compact = native_frame(&ctx, &mut app, 510, 990, 8.5, vec![], &mut atlas);
    assert!(locate(&compact, "Lens controls").is_some() && locate(&compact, "Export UV map").is_some());
    assert!(!app.lens_maps.busy());
}

#[test]
fn glare_workbench_supports_live_filter_and_independent_view_controls() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    let mut atlas = HashMap::new();
    app.scan = None;
    app.page = Page::GlareKernel;
    let locate = |out: &egui::FullOutput, text: &str| out.shapes.iter().rev().find_map(|shape|
        position(&shape.shape, text).filter(|p| shape.clip_rect.contains(*p)));
    let click = |pos| vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ];
    let (w, h) = (1300, 840);
    let mut now = 0.;
    let mut draw = |app: &mut App, atlas: &mut HashMap<TextureId, Tex>, events| {
        now += 0.07;
        native_frame(&ctx, app, w, h, now, events, atlas)
    };
    draw(&mut app, &mut atlas, vec![]);
    let mut ready = draw(&mut app, &mut atlas, vec![]);
    let dir = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    for _ in 0..100 {
        if locate(&ready, "Preparing preview…").is_none() && locate(&ready, "Updating preview…").is_none() { break; }
        std::thread::sleep(std::time::Duration::from_millis(10));
        ready = draw(&mut app, &mut atlas, vec![]);
    }
    let baseline = ready.shapes.iter().filter_map(|s| match &s.shape {
        egui::Shape::Mesh(mesh) if mesh.texture_id != TextureId::Managed(0) => Some(mesh.texture_id),
        _ => None,
    }).collect::<Vec<_>>();
    assert!(!baseline.is_empty(), "viewer must paint a generated filter texture");
    for title in ["Halo detail", "Linear", "Fit", "Round",
        "8 rays", "Spread", "Ray strength", "Angle", "Reset", "Output",
        "257 px", "Export HDR"]
    {
        assert!(locate(&ready, title).is_some(), "{title} missing");
    }
    assert!(locate(&ready, "Filter preview").is_none(), "the viewer must not reserve a title row");
    assert!(locate(&ready, "Halo detail").unwrap().x < locate(&ready, "Filter shape").unwrap().x);
    let output = locate(&ready, "Output").unwrap();
    let size = locate(&ready, "257 px").unwrap();
    let export = locate(&ready, "Export HDR").unwrap();
    assert!(output.x < size.x && size.x < export.x);
    assert!((size.y - export.y).abs() < 3. && (output.y - export.y).abs() < 3., "output {output:?}, size {size:?}, export {export:?}");
    assert!(locate(&ready, "Filter only · Apply the HDR to your render in V-Ray VFB.").is_some());
    let spread = locate(&ready, "Spread").unwrap();
    let field = locate(&ready, "0.18").unwrap();
    let slider = pos2(spread.x + (field.x - spread.x) * 0.69, spread.y);
    let linear = locate(&ready, "Linear").unwrap();
    if let Some(dir) = &dir { write_frame(&ctx, ready, &atlas, w, h, &dir.join("RayKit-Glare-Filter.ppm")); }
    draw(&mut app, &mut atlas, click(size));
    let mut dropdown = draw(&mut app, &mut atlas, vec![egui::Event::PointerGone]);
    for _ in 0..8 {
        if locate(&dropdown, "513 px").is_some() { break; }
        dropdown = draw(&mut app, &mut atlas, vec![]);
    }
    assert!(locate(&dropdown, "129 px").is_some());
    let high = locate(&dropdown, "513 px").unwrap();
    if let Some(dir) = &dir { write_frame(&ctx, dropdown, &atlas, w, h, &dir.join("RayKit-Glare-Output-Menu.ppm")); }
    draw(&mut app, &mut atlas, click(high));
    assert_eq!(app.glare_kernel.capture_state().0.side, 513);
    draw(&mut app, &mut atlas, click(linear));
    let linear_frame = draw(&mut app, &mut atlas, vec![egui::Event::PointerGone]);
    assert!(linear_frame.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Mesh(mesh)
        if mesh.texture_id != TextureId::Managed(0) && !baseline.contains(&mesh.texture_id))));
    let zoom = locate(&linear_frame, "+").unwrap();
    draw(&mut app, &mut atlas, click(zoom));
    let zoomed = draw(&mut app, &mut atlas, vec![]);
    assert!(locate(&zoomed, "2×").is_some());
    let start = pos2(270., 380.);
    draw(&mut app, &mut atlas, vec![egui::Event::PointerMoved(start),
        egui::Event::PointerButton { pos:start, button:PointerButton::Primary,pressed:true,modifiers:Modifiers::NONE }]);
    let end = start + vec2(45., 31.);
    draw(&mut app, &mut atlas, vec![egui::Event::PointerMoved(end)]);
    draw(&mut app, &mut atlas, vec![egui::Event::PointerButton { pos:end, button:PointerButton::Primary,pressed:false,modifiers:Modifiers::NONE }]);
    assert!(app.glare_kernel.capture_state().1.length() > 10.);
    let fit = locate(&zoomed, "Fit").unwrap();
    draw(&mut app, &mut atlas, click(fit));
    let reset = draw(&mut app, &mut atlas, vec![]);
    assert_eq!(app.glare_kernel.capture_state().1, Vec2::ZERO);
    assert!(locate(&reset, "2×").is_none());
    let eight = locate(&reset, "8 rays").unwrap();
    let mut changed = draw(&mut app, &mut atlas, click(eight));
    for _ in 0..100 {
        if changed.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Mesh(mesh)
            if mesh.texture_id != TextureId::Managed(0) && !baseline.contains(&mesh.texture_id)
                && !linear_frame.shapes.iter().any(|old| matches!(&old.shape, egui::Shape::Mesh(m) if m.texture_id == mesh.texture_id)))) { break; }
        std::thread::sleep(std::time::Duration::from_millis(10));
        changed = draw(&mut app, &mut atlas, vec![egui::Event::PointerGone]);
    }
    assert!(changed.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Mesh(mesh)
        if mesh.texture_id != TextureId::Managed(0) && !baseline.contains(&mesh.texture_id)
            && !linear_frame.shapes.iter().any(|old| matches!(&old.shape, egui::Shape::Mesh(m) if m.texture_id == mesh.texture_id)))));
    if let Some(dir) = &dir { write_frame(&ctx, changed, &atlas, w, h, &dir.join("RayKit-Glare-Linear.ppm")); }
    let press = slider - vec2(18., 0.);
    draw(&mut app, &mut atlas, vec![egui::Event::PointerMoved(press),
        egui::Event::PointerButton { pos:press, button:PointerButton::Primary,pressed:true,modifiers:Modifiers::NONE }]);
    draw(&mut app, &mut atlas, vec![egui::Event::PointerMoved(slider)]);
    draw(&mut app, &mut atlas, vec![egui::Event::PointerButton { pos:slider, button:PointerButton::Primary,pressed:false,modifiers:Modifiers::NONE }]);
    assert!(app.glare_kernel.capture_state().0.spread > 0.20, "spread rail did not update recipe");
    let narrow = native_frame(&ctx, &mut app, 510, 950, 20., vec![egui::Event::PointerGone], &mut atlas);
    assert!(locate(&narrow, "Halo detail").unwrap().y < locate(&narrow, "Filter shape").unwrap().y);
    assert!(locate(&narrow, "Export HDR").is_some());
}

#[test]
fn main_viewer_keeps_file_color_comparison_and_geometry_controls() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    app.scan = None;
    let mut atlas = HashMap::new();
    let dir = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    let folder = std::env::temp_dir().join(format!("raykit-main-viewer-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
    let _cleanup = Cleanup(folder.clone());
    let (w, h) = (1320, 850);
    let mut now = 0.;
    let mut draw = |app: &mut App, atlas: &mut HashMap<TextureId, Tex>, events| {
        now += 0.16;
        native_frame(&ctx, app, w, h, now, events, atlas)
    };
    let locate = |out: &egui::FullOutput, text: &str| out.shapes.iter().rev().find_map(|shape|
        position(&shape.shape, text).filter(|p| shape.clip_rect.contains(*p)));
    let click = |pos| vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ];
    app.page = Page::Viewer;
    let empty = draw(&mut app, &mut atlas, vec![]);
    assert!(locate(&empty, "Open source").is_some() && locate(&empty, "Open a source to inspect it here").is_some());
    if let Some(dir) = &dir { write_frame(&ctx, empty, &atlas, w, h, &dir.join("RayKit-Viewer-Empty.ppm")); }

    let first = write_viewer_fixture(&folder, 1001);
    let other = folder.join("sample-B.png");
    let linear = image::open(&first).unwrap().to_rgb32f();
    let pixels = image::RgbImage::from_fn(720, 400, |x,y| {
        let v = linear.get_pixel(x,y).0;
        image::Rgb([0,1,2].map(|i| (v[i].clamp(0.,1.).powf(0.47) * [224.,249.,249.][i]) as u8))
    });
    pixels.save(&other).unwrap();
    app.load_viewer(&ctx, Slot::Source, first);
    let load = |app: &mut App| {
        let deadline = Instant::now() + std::time::Duration::from_secs(4);
        while app.viewer.loading() {
            assert!(Instant::now() < deadline, "Viewer fixture timed out");
            app.viewer.tick(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    load(&mut app);
    assert!(app.viewer.has_image());
    let source = draw(&mut app, &mut atlas, vec![]);
    for title in ["sample.1001.exr", "Add comparison", "Hide panel", "Color management", "Render element", "Beauty", "Exposure", "Fit", "1:1"] {
        assert!(locate(&source, title).is_some(), "{title} missing");
    }
    assert!(locate(&source, "sample.1001.exr").unwrap().x > locate(&source, "Render element").unwrap().x);
    let color = locate(&source, "Color management").unwrap();
    if let Some(dir) = &dir { write_frame(&ctx, source, &atlas, w, h, &dir.join("RayKit-Viewer-EXR.ppm")); }
    draw(&mut app, &mut atlas, click(color));
    let mut options = draw(&mut app, &mut atlas, vec![egui::Event::PointerGone]);
    for _ in 0..7 { options = draw(&mut app, &mut atlas, vec![]); }
    for title in ["Config", "Tool", "Input space", "Display", "View", "Browse…", "Apply OCIO", "Use sRGB", "Read views"] {
        assert!(locate(&options, title).is_some(), "{title} missing in color panel");
    }
    if let Some(dir) = &dir { write_frame(&ctx, options, &atlas, w, h, &dir.join("RayKit-Viewer-Color.ppm")); }
    draw(&mut app, &mut atlas, click(color));
    app.load_viewer(&ctx, Slot::Result, other);
    load(&mut app);
    assert!(app.viewer.has_result());
    let compare = draw(&mut app, &mut atlas, vec![egui::Event::PointerGone]);
    assert!(locate(&compare,"A  /  SOURCE").is_some() && locate(&compare,"B  /  RESULT").is_some());
    let b = locate(&compare, "sample-B.png").unwrap();
    let row = compare.shapes.iter().find_map(|shape| match &shape.shape {
        egui::Shape::Rect(body) if body.rect.height() == 48. && body.rect.contains(b) => Some(body.rect),
        _ => None,
    }).unwrap();
    let clear = pos2(row.right() - 17., row.center().y);
    if let Some(dir) = &dir { write_frame(&ctx, compare, &atlas, w, h, &dir.join("RayKit-Viewer-Compare.ppm")); }
    draw(&mut app, &mut atlas, click(clear));
    assert!(!app.viewer.has_result() && app.viewer.has_image());
    let first = folder.join("sequence.0042.png");
    let last = folder.join("sequence.0043.png");
    let cooler = image::RgbImage::from_fn(720, 400, |x,y| {
        let rgb = pixels.get_pixel(x,y).0;
        image::Rgb([rgb[0].saturating_sub(9), rgb[1], rgb[2].saturating_add(15)])
    });
    cooler.save(&first).unwrap();
    pixels.save(&last).unwrap();
    app.viewer_sequence.open(&ctx, first, &mut app.viewer);
    let mut sequence = draw(&mut app, &mut atlas, vec![]);
    let wait = Instant::now() + std::time::Duration::from_secs(4);
    while locate(&sequence,"42  /  43").is_none() || app.viewer.loading() {
        assert!(Instant::now() < wait);
        std::thread::sleep(std::time::Duration::from_millis(8));
        sequence = draw(&mut app, &mut atlas, vec![]);
    }
    assert!(app.viewer_sequence.active() && app.viewer.has_image());
    for title in ["sequence.0042.png", "Open still", "24 fps", "Frames 42–43"] {
        assert!(locate(&sequence,title).is_some(), "{title} missing in sequence inspector");
    }
    let hide = locate(&sequence,"Hide panel").unwrap();
    if let Some(dir) = &dir {
        write_frame(&ctx, sequence, &atlas, w, h, &dir.join("RayKit-Viewer-Sequence.ppm"));
    }
    draw(&mut app, &mut atlas, click(hide));
    for _ in 0..12 { draw(&mut app, &mut atlas, vec![]); }
    let focus = draw(&mut app, &mut atlas, vec![egui::Event::PointerGone]);
    assert!(locate(&focus,"Files").is_none());
    assert!(locate(&focus,"42  /  43").is_some() && app.viewer.has_image());
    let show = locate(&focus,"Show panel").unwrap();
    if let Some(dir) = &dir { write_frame(&ctx, focus, &atlas, w, h, &dir.join("RayKit-Viewer-Focus.ppm")); }
    draw(&mut app, &mut atlas, click(show));
    for _ in 0..12 { draw(&mut app, &mut atlas, vec![]); }
    let open = draw(&mut app, &mut atlas, vec![egui::Event::PointerGone]);
    assert!(locate(&open,"Frames 42–43").is_some());
    // Click the transport's middle Play icon using the counter as the anchor.
    let seq = draw(&mut app, &mut atlas, vec![]);
    let counter = locate(&seq,"42  /  43").unwrap();
    let play = counter + vec2(50., -23.);
    draw(&mut app, &mut atlas, click(play));
    let wait = Instant::now() + std::time::Duration::from_secs(4);
    loop {
        let seq = draw(&mut app, &mut atlas, vec![egui::Event::PointerGone]);
        if locate(&seq,"Source    sequence.0043.png").is_some() && !app.viewer.loading() { break; }
        assert!(Instant::now() < wait, "transport did not play the next frame");
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
    app.load_viewer(&ctx, Slot::Source, write_viewer_fixture(&folder, 1001));
    load(&mut app);
    assert!(!app.viewer_sequence.active());
    let narrow = native_frame(&ctx,&mut app,660,620,40.,vec![egui::Event::PointerGone],&mut atlas);
    assert!(locate(&narrow,"sample.1001.exr").is_some() && locate(&narrow,"Color management").is_some());
    assert!(locate(&narrow,"Render element").is_some());
    let object = folder.join("studio-object.obj");
    fs::write(&object, "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nf 1 2 3\nf 1 4 2\nf 1 3 4\nf 2 4 3\n").unwrap();
    app.load_viewer(&ctx,Slot::Source,object);
    load(&mut app);
    assert!(app.viewer.has_mesh());
    let mesh = native_frame(&ctx,&mut app,w,h,42.,vec![egui::Event::PointerGone],&mut atlas);
    assert!(locate(&mesh,"Shaded").is_some() && locate(&mesh,"Fit / reset").is_some());
    assert!(locate(&mesh,"4 vertices · 4 faces").is_some());
    assert!(locate(&mesh,"Exposure").is_none());
    if let Some(dir) = &dir { write_frame(&ctx, mesh, &atlas, w, h, &dir.join("RayKit-Viewer-Geometry.ppm")); }
}

#[test]
fn jobs_workbench_selects_filters_copies_and_stops_without_losing_active_jobs() {
    let dir = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    let mut atlas = HashMap::new();
    app.scan = None;
    let (w,h) = (1300, 870);
    native_frame(&ctx,&mut app,w,h,0.,vec![],&mut atlas);
    let nav = native_frame(&ctx,&mut app,w,h,0.25,vec![],&mut atlas);
    let pos = nav.shapes.iter().find_map(|s| position(&s.shape, "Jobs").filter(|p|s.clip_rect.contains(*p))).unwrap();
    let click = |pos| vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {pos,button:PointerButton::Primary,pressed:true,modifiers:Modifiers::NONE},
        egui::Event::PointerButton {pos,button:PointerButton::Primary,pressed:false,modifiers:Modifiers::NONE},
    ];
    native_frame(&ctx,&mut app,w,h,0.5,click(pos),&mut atlas);
    assert!(app.page == Page::Jobs);
    let empty = native_frame(&ctx,&mut app,w,h,0.75,vec![egui::Event::PointerGone],&mut atlas);
    assert!(empty.shapes.iter().any(|s| position(&s.shape,"Open Studio").is_some()));
    if let Some(dir) = &dir { write_frame(&ctx,empty,&atlas,w,h,&dir.join("RayKit-Jobs-Empty.ppm")); }
    let (_sender, events) = std::sync::mpsc::channel();
    let job = Job {
        events,
        cancel: Default::default(),
        telemetry: Default::default(),
        progress: Default::default(),
        timing: None,
    };
    let record = |id, t, state, input, output| Record {
        extra: job_journal::Extra { start: 1_796_521_778, ..Default::default() }, id, t, state, input: PathBuf::from(input), output: PathBuf::from(output),
        at: Instant::now(), elapsed: Some(Duration::from_secs(42)),
        logs: VecDeque::new(), job: None, reason: None, vfb_requested: false,
        frame_queue: None, timing: None,
    };
    let mut active = record(1, Tool::Render, State::Running, "studio-shot.vrscene", "studio-shot.exr");
    let mut progress = crate::render_progress::RenderProgress::preparing(42);
    progress.phase = crate::render_progress::Phase::Rendering;
    progress.percent = Some(62.);
    progress.eta = Some(Duration::from_secs(26));
    *job.progress.lock().unwrap() = Some(progress);
    let cancel = job.cancel.clone();
    active.job = Some(job);
    active.logs.extend(["Loading test scene…", "Preparing render buckets…", "Rendering preview frame…"].map(String::from));
    let done = record(2, Tool::Denoise, State::Done, "product.exr", "product-denoised.exr");
    let mut failed = record(3, Tool::Tiled, State::Failed, "texture.tif", "texture-tiled.exr");
    failed.reason = Some("Demo: source texture could not be opened.".into());
    app.jobs.extend([active,done,failed]);
    let at = |out: &egui::FullOutput, title: &str| out.shapes.iter().find_map(|s|
        position(&s.shape, title).filter(|p| s.clip_rect.contains(*p)));
    native_frame(&ctx,&mut app,w,h,1.0,vec![],&mut atlas);
    let details = native_frame(&ctx,&mut app,w,h,1.25,vec![],&mut atlas);
    assert!(app.opened_job == Some(1));
    assert!(at(&details,"Rendering preview frame…").is_some());
    assert!(at(&details,"Job list").unwrap().x < at(&details,"Process log").unwrap().x);
    assert!(at(&details,"Rendering frame · #42").is_some());
    let copy = at(&details,"Copy log").unwrap();
    let failure = at(&details,"texture.tif");
    if let Some(dir) = &dir { write_frame(&ctx,details,&atlas,w,h,&dir.join("RayKit-Jobs-Running.ppm")); }

    let copied = native_frame(&ctx,&mut app,w,h,1.5,click(copy),&mut atlas);
    assert!(copied.platform_output.commands.iter().any(|c| matches!(c,
        egui::OutputCommand::CopyText(t) if t == "Loading test scene…\nPreparing render buckets…\nRendering preview frame…")));
    native_frame(&ctx,&mut app,w,h,1.75,click(failure.expect("failed job row is reachable")),&mut atlas);
    let failed = native_frame(&ctx,&mut app,w,h,2.0,vec![egui::Event::PointerGone],&mut atlas);
    assert!(app.opened_job == Some(3));
    assert!(at(&failed,"Demo: source texture could not be opened.").is_some());
    let finish_filter = at(&failed,"Finished").unwrap();
    if let Some(dir) = &dir { write_frame(&ctx,failed,&atlas,w,h,&dir.join("RayKit-Jobs-Failed.ppm")); }

    native_frame(&ctx,&mut app,w,h,2.25,click(finish_filter),&mut atlas);
    let finished = native_frame(&ctx,&mut app,w,h,2.5,vec![egui::Event::PointerGone],&mut atlas);
    assert!(at(&finished,"studio-shot.vrscene").is_none());
    let denoise = at(&finished,"Denoise").unwrap();
    native_frame(&ctx,&mut app,w,h,2.75,click(denoise),&mut atlas);
    let done = native_frame(&ctx,&mut app,w,h,3.0,vec![egui::Event::PointerGone],&mut atlas);
    assert!(at(&done,"Compare before / after").is_some());
    let all = at(&done,"All").unwrap();
    native_frame(&ctx,&mut app,w,h,3.25,click(all),&mut atlas);
    let clear = native_frame(&ctx,&mut app,w,h,3.5,vec![egui::Event::PointerGone],&mut atlas);
    let clear = at(&clear,"Clear finished jobs").unwrap();
    native_frame(&ctx,&mut app,w,h,3.75,click(clear),&mut atlas);
    assert!(app.jobs.len() == 2 && app.jobs[0].id == 1 && app.jobs.iter().any(|j| j.state == State::Failed));
    assert!(!cancel.load(Ordering::Acquire));
    let active = native_frame(&ctx,&mut app,w,h,3.90,vec![egui::Event::PointerGone],&mut atlas);
    native_frame(&ctx,&mut app,w,h,3.95,click(at(&active,"studio-shot.vrscene").unwrap()),&mut atlas);
    let compact = native_frame(&ctx,&mut app,660,620,4.0,vec![egui::Event::PointerGone],&mut atlas);
    let compact_job = at(&compact,"Job list");
    let compact_stop = at(&compact,"Stop job");
    if let Some(dir) = &dir { write_frame(&ctx,compact,&atlas,660,620,&dir.join("RayKit-Jobs-Compact.ppm")); }
    assert!(compact_job.is_some() && compact_stop.is_some(), "compact list={compact_job:?}, stop={compact_stop:?}");
    let ready = native_frame(&ctx,&mut app,w,h,4.25,vec![egui::Event::PointerGone],&mut atlas);
    native_frame(&ctx,&mut app,w,h,4.5,click(at(&ready,"Stop job").unwrap()),&mut atlas);
    assert!(cancel.load(Ordering::Acquire) && app.jobs[0].state == State::Stopping);
}

#[test]
fn jobs_tracks_a_real_glare_export_without_a_vendor_process() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    app.scan = None;
    let folder = std::env::temp_dir().join(format!("raykit-job-glare-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    struct Temp(PathBuf);
    impl Drop for Temp { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
    let _temp = Temp(folder.clone());
    let target = folder.join("lens-glare.hdr");
    app.glare_kernel.start_export(&ctx, target.clone());
    app.sync_job_observations();
    assert!(app.jobs[0].active());
    app.page = Page::Jobs;
    let mut atlas = HashMap::new();
    let limit = Instant::now() + Duration::from_secs(5);
    let mut time = 0.;
    while app.jobs[0].active() {
        native_frame(&ctx,&mut app,1040,670,time,vec![],&mut atlas);
        time += 0.02;
        assert!(Instant::now() < limit);
        thread::sleep(Duration::from_millis(8));
    }
    assert_eq!(app.jobs.len(),1);
    assert!(app.jobs[0].state == State::Done && app.jobs[0].output == target);
    assert!(image::open(&target).is_ok());
    app.jobs.clear();
    app.sync_job_observations();
    assert!(app.jobs.is_empty(), "cleared observations cannot return");
}


#[test]
fn settings_sections_reflow_and_open_without_changing_installation() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    let mut atlas = HashMap::new();
    app.scan = None;
    app.profiles.clear();
    app.resolved_root = None;
    app.saved_root.clear();
    app.root.clear();
    app.tools.fill(None);
    let (w,h) = (1300, 850);
    let mut time = 0.;
    let mut draw = |app: &mut App, atlas: &mut HashMap<TextureId,Tex>, events| {
        time += 0.16;
        native_frame(&ctx,app,w,h,time,events,atlas)
    };
    let at = |out: &egui::FullOutput, name: &str| out.shapes.iter().find_map(|s|
        position(&s.shape,name).filter(|p| s.clip_rect.contains(*p)));
    let click = |pos| vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {pos,button:PointerButton::Primary,pressed:true,modifiers:Modifiers::NONE},
        egui::Event::PointerButton {pos,button:PointerButton::Primary,pressed:false,modifiers:Modifiers::NONE},
    ];
    let dir = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from);
    app.page = Page::Settings;
    draw(&mut app,&mut atlas,vec![]);
    let initial = draw(&mut app,&mut atlas,vec![]);
    for text in ["Installation", "Diagnostics", "Utilities", "Compatibility", "V-Ray installations", "No installation detected", "Rescan installations", "Manual folder"] {
        assert!(at(&initial,text).is_some(), "missing {text}");
    }
    let install = at(&initial,"Installation").unwrap();
    let diagnostics = at(&initial,"Diagnostics").unwrap();
    let utilities = initial.shapes.iter().find_map(|shape| position(&shape.shape,"Utilities")
        .filter(|p| p.y > 150. && shape.clip_rect.contains(*p))).unwrap();
    let compatibility = at(&initial,"Compatibility").unwrap();
    let manual = at(&initial,"Manual folder").unwrap();
    if let Some(dir) = &dir { write_frame(&ctx,initial,&atlas,w,h,&dir.join("RayKit-Settings-Installation.ppm")); }

    draw(&mut app,&mut atlas,click(manual));
    let edit = draw(&mut app,&mut atlas,vec![egui::Event::PointerGone]);
    assert!(app.manual_open && at(&edit,"Browse").is_some() && at(&edit,"Use this folder").is_some());
    if let Some(dir) = &dir { write_frame(&ctx,edit,&atlas,w,h,&dir.join("RayKit-Settings-Manual.ppm")); }

    use crate::installation_check::{Report,ToolCheck};
    app.installation_probe_report = Some(Report {
        renderer: ToolCheck::Renderer { version: "7.40.06".into() },
        denoiser: ToolCheck::Error("Demo: the denoiser did not return help.".into()),
    });
    draw(&mut app,&mut atlas,click(diagnostics));
    let check = draw(&mut app,&mut atlas,vec![egui::Event::PointerGone]);
    for text in ["Installation check","Run check","Version read","Check failed","Copy report","Save TXT"] {
        assert!(at(&check,text).is_some(), "missing diagnostic action: {text}");
    }
    if let Some(dir) = &dir { write_frame(&ctx,check,&atlas,w,h,&dir.join("RayKit-Settings-Diagnostics.ppm")); }

    let root = PathBuf::from("C:/Program Files/Chaos/Synthetic demo installation/Long name used to verify the layout");
    app.resolved_root = Some(root.clone());
    app.profiles.push(InstallProfile { root: root.clone(), label: "V-Ray Demo Install".into(), version: Some("7.40.06".into()), tool_count: 2 });
    app.tools[idx(Tool::Render)] = Some(root.join("bin/vray.exe"));
    app.tools[idx(Tool::Denoise)] = Some(root.join("bin/vdenoise.exe"));
    draw(&mut app,&mut atlas,click(utilities));
    let tools = draw(&mut app,&mut atlas,vec![egui::Event::PointerGone]);
    let statuses = ["Detected utilities","Found","Missing","Copy path"].map(|title| (title, at(&tools,title)));
    if let Some(dir) = &dir { write_frame(&ctx,tools,&atlas,w,h,&dir.join("RayKit-Settings-Utilities.ppm")); }
    assert!(statuses.iter().all(|(_, pos)| pos.is_some()), "utilities: {statuses:?}");

    draw(&mut app,&mut atlas,click(compatibility));
    let info = draw(&mut app,&mut atlas,vec![egui::Event::PointerGone]);
    assert!(at(&info,"VRMesh previews").is_some());
    draw(&mut app,&mut atlas,click(install));
    native_frame(&ctx,&mut app,660,570,15.,vec![],&mut atlas);
    let narrow = native_frame(&ctx,&mut app,660,570,15.25,vec![egui::Event::PointerGone],&mut atlas);
    for title in ["Installation","Diagnostics","Utilities","Compatibility","V-Ray Demo Install","Copy path","Hide manual folder","Browse"] {
        assert!(at(&narrow,title).is_some(), "{title} missing in compact Settings");
    }
    assert!(app.saved_root.is_empty(), "opening sections must not switch the installation");
    if let Some(dir) = &dir { write_frame(&ctx,narrow,&atlas,660,570,&dir.join("RayKit-Settings-Compact.ppm")); }
    let wide = native_frame(&ctx,&mut app,1010,470,17.,vec![],&mut atlas);
    let pane = wide.shapes.iter().find_map(|s| position(&s.shape,"Utilities")
        .filter(|p|p.y>145. && s.clip_rect.contains(*p))).unwrap();
    native_frame(&ctx,&mut app,1010,470,17.25,click(pane),&mut atlas);
    let before = native_frame(&ctx,&mut app,1010,470,17.5,vec![egui::Event::PointerGone],&mut atlas);
    let nav_before = at(&before,"Diagnostics").unwrap();
    native_frame(&ctx,&mut app,1010,470,17.75,vec![
        egui::Event::PointerMoved(pos2(820.,330.)),
        egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,delta:vec2(0.,-900.),modifiers:Modifiers::NONE},
    ],&mut atlas);
    let after = native_frame(&ctx,&mut app,1010,470,18.1,vec![],&mut atlas);
    assert_eq!(at(&after,"Diagnostics"),Some(nav_before), "sidebar moved while the list scrolled");

}

#[test]
fn feedback_layout_keeps_monitors_and_presets_visible_at_default_size() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    app.scan = None;
    let mut atlas = HashMap::new();
    let width = 1100;
    let height = 730;
    let visible = |out: &egui::FullOutput, name: &str| {
        out.shapes.iter().find_map(|clipped| match &clipped.shape {
            Shape::Text(text) if text.galley.text() == name
                && clipped.clip_rect.contains_rect(text.visual_bounding_rect()) =>
                Some(text.visual_bounding_rect().center()),
            _ => None,
        }).unwrap_or_else(|| panic!("missing or clipped at 1100×730: {name}"))
    };
    app.page = Page::Flow(Tool::Render);
    native_frame(&ctx, &mut app, width, height, 1., vec![], &mut atlas);
    let render = native_frame(&ctx, &mut app, width, height, 1.3, vec![], &mut atlas);
    let preset = visible(&render, "Render presets");
    let monitor = visible(&render, "Resource monitor");
    assert!(preset.x < monitor.x && preset.y > monitor.y);
    for caption in ["CPU", "GPU", "RAM", "VRAM", "No live samples", "Scene frame", "Render frame", "Render overrides"] {
        visible(&render, caption);
    }
    let click = |p| {
        let mut events = vec![egui::Event::PointerMoved(p)];
        events.extend([true, false].map(|pressed| egui::Event::PointerButton {
            pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
        }));
        events
    };
    native_frame(&ctx, &mut app, width, height, 1.5, click(preset), &mut atlas);
    native_frame(&ctx, &mut app, width, height, 1.7, vec![], &mut atlas);
    let modal = native_frame(&ctx, &mut app, width, height, 1.9, vec![], &mut atlas);
    let done = visible(&modal, "Done");
    visible(&modal, "Save current settings");
    if let Some(dir) = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from) {
        write_frame(&ctx, render, &atlas, width, height, &dir.join("RayKit-Feedback-Render.ppm"));
        write_frame(&ctx, modal, &atlas, width, height, &dir.join("RayKit-Feedback-Presets.ppm"));
    }
    native_frame(&ctx, &mut app, width, height, 2.1, click(done), &mut atlas);
    app.page = Page::Server;
    let server = native_frame(&ctx, &mut app, width, height, 2.5, vec![], &mut atlas);
    let monitor = visible(&server, "Server resources");
    let logs = visible(&server, "Server transcript");
    assert!(monitor.x > 600. && monitor.y > logs.y);
    for caption in ["CPU", "GPU", "RAM", "VRAM", "No live samples"] {
        visible(&server, caption);
    }
    if let Some(dir) = std::env::var_os("RAYKIT_QA_OUTPUT").map(PathBuf::from) {
        write_frame(&ctx, server, &atlas, width, height, &dir.join("RayKit-Feedback-Server.ppm"));
    }
}

#[test]
fn moved_and_resized_utility_workspace_keeps_navigation_reachable() {
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    app.scan = None;
    app.page = Page::Studio;
    let mut atlas = HashMap::new();
    let mut time = 1.;
    for (w, h) in [(1100, 730), (660, 470), (1480, 610), (690, 830), (1100, 730)] {
        let out = native_frame(&ctx, &mut app, w, h, time, vec![egui::Event::PointerGone], &mut atlas);
        let button = out.shapes.iter().find_map(|s| position(&s.shape, "Denoise")
            .filter(|p| s.clip_rect.contains(*p))).expect("Denoise must remain reachable");
        time += 0.3;
        let mut events = vec![egui::Event::PointerMoved(button)];
        events.extend([true, false].map(|pressed| egui::Event::PointerButton {
            pos: button, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
        }));
        native_frame(&ctx, &mut app, w, h, time, events, &mut atlas);
        assert!(app.page == Page::Flow(Tool::Denoise), "Denoise click lost at {w}×{h}");
        app.page = Page::Studio;
        time += 0.3;
    }
}


#[test]
fn capture_motion_preview() {
    let Some(out_dir) = std::env::var_os("RAYKIT_MOTION_CAPTURE").map(PathBuf::from) else { return; };
    let ctx = Context::default();
    let mut app = App::new(&ctx);
    app.scan = None;
    app.page = Page::Flow(Tool::Render);
    let mut atlas = HashMap::new();
    let (w, h) = (860, 580);
    let mut view = native_frame(&ctx, &mut app, w, h, 0.8, Vec::new(), &mut atlas);
    let mut sequence = 0;
    // 24 fps, with time to see where each control is before it moves.
    for (caption, start, samples) in [
        ("", 1., 7), ("Utilities", 1.5, 17), ("Denoise", 2.5, 20),
        ("Settings", 3.5, 17), ("Diagnostics", 4.5, 16), ("Render", 5.5, 17),
    ] {
        let events = if caption.is_empty() {
            Vec::new()
        } else {
            let pos = view.shapes.iter().find_map(|s| {
                position(&s.shape, caption).filter(|p| s.clip_rect.contains(*p))
            }).unwrap_or_else(|| panic!("could not find {caption}"));
            let mut events = vec![egui::Event::PointerMoved(pos)];
            events.extend([true, false].map(|pressed| egui::Event::PointerButton {
                pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
            }));
            events
        };
        for i in 0..samples {
            let input = if i == 0 { events.clone() } else { Vec::new() };
            view = native_frame(&ctx, &mut app, w, h, start + i as f64 / 24., input, &mut atlas);
            write_frame(&ctx, view.clone(), &atlas, w, h, &out_dir.join(format!("motion-{sequence:03}.ppm")));
            sequence += 1;
        }
    }
    assert!(app.page == Page::Flow(Tool::Render));
}

#[path = "motion_review.rs"]
mod motion_review;
