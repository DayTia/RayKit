use super::{Scratch, standalone_profile_triangle};
use crate::core::{
    Event, Options, RenderEngine, RenderOverrides, Request, Tool, discover, start_local_render,
};
use std::{
    path::PathBuf,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Expected {
    Completed,
    HistoryTempFailure,
}

fn run(engine: RenderEngine) {
    let expected = match std::env::var("RAYKIT_HEADLESS_EXPECT").as_deref() {
        Ok("completed") | Err(std::env::VarError::NotPresent) => Expected::Completed,
        Ok("history-temp-failure") => Expected::HistoryTempFailure,
        _ => panic!("RAYKIT_HEADLESS_EXPECT must be completed or history-temp-failure"),
    };
    let s = Scratch::new();
    let root = PathBuf::from(
        std::env::var_os("RAYKIT_CHAOS_TOOLS").expect("set the V-Ray installation root"),
    );
    let executable = discover(Tool::Render, Some(&root)).expect("installed V-Ray Standalone");
    let scene = s.0.join("headless smoke.vrscene");
    let output = s.0.join("headless smoke.exr");
    let source = standalone_profile_triangle(3);
    std::fs::write(&scene, &source).unwrap();
    let job = start_local_render(
        Request {
            tool: Tool::Render,
            executable,
            input: scene.clone(),
            output: output.clone(),
            options: Options {
                render_overrides: RenderOverrides {
                    engine,
                    threads: Some(2),
                    size: Some([96, 64]),
                    ..Default::default()
                },
                ..Default::default()
            },
        },
        1,
        true,
        false,
    )
    .unwrap();

    let deadline = Instant::now() + Duration::from_secs(60);
    let result = loop {
        match job
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(Event::Log(line)) => eprintln!("{line}"),
            Ok(Event::Done(result)) => break result,
            Err(e) => {
                job.cancel.store(true, Ordering::Release);
                let stop_deadline = Instant::now() + Duration::from_secs(8);
                while let Ok(event) = job
                    .events
                    .recv_timeout(stop_deadline.saturating_duration_since(Instant::now()))
                {
                    if matches!(event, Event::Done(_)) || Instant::now() >= stop_deadline {
                        break;
                    }
                }
                panic!("{engine:?} headless job failed to report completion: {e}");
            }
        }
    };

    assert_eq!(
        std::fs::read_to_string(&scene).unwrap(),
        source,
        "source modified"
    );
    match expected {
        Expected::Completed => {
            assert_eq!(
                result.expect("headless render must actually succeed"),
                output
            );
            let rgb = image::ImageReader::open(&output)
                .unwrap()
                .decode()
                .unwrap()
                .to_rgb32f();
            assert_eq!(rgb.dimensions(), (96, 64));
            assert!(
                rgb.pixels()
                    .any(|p| p.0[1] > 0.1 && p.0[1] > (p.0[0] + p.0[2]) / 2.),
                "expected the lit green fixture, not an empty frame"
            );
        }
        Expected::HistoryTempFailure => {
            let failure = result.expect_err("known-failure mode must reproduce the VFB failure");
            assert!(
                failure.contains("temporary file for Frame Buffer history (exit code: 3)"),
                "{failure}"
            );
            assert!(failure.contains("wrote a temporary frame"), "{failure}");
            assert!(
                matches!(
                    std::fs::symlink_metadata(&output),
                    Err(ref error) if error.kind() == std::io::ErrorKind::NotFound
                ),
                "failed render left an output at the requested path"
            );
            eprintln!("REPRODUCED: V-Ray history failed; RayKit published no image.");
        }
    }
}

#[test]
#[ignore = "requires a licensed standalone installation on Windows; renders an isolated CPU fixture"]
fn chaos_headless_cpu_publication_contract() {
    run(RenderEngine::Cpu);
}

#[test]
#[ignore = "requires a licensed standalone installation and an idle RTX GPU on Windows"]
fn chaos_headless_rtx_publication_contract() {
    run(RenderEngine::Rtx);
}
