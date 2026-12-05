use super::*;
use crate::frame_capture::preview::PreviewState;
use crate::media::probe::parse_ffprobe_json;

#[test]
fn identical_requests_from_distinct_editors_cannot_cross_settle() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/ffprobe/complete_inventory.json");
    let source = SourceIdentity::read(&path).unwrap();
    let media = parse_ffprobe_json(
        &path,
        include_bytes!("../../../tests/fixtures/ffprobe/complete_inventory.json"),
    )
    .unwrap();
    let mut first = FrameCaptureEditorState::new(1, Some(source.clone()), &media);
    let mut second = FrameCaptureEditorState::new(2, Some(source), &media);
    let position = first.selection.valid_position(&media).unwrap();
    let now = Instant::now();
    first
        .schedule_preview(&media, Some(position), PositionSettle::Immediate, now)
        .unwrap();
    second
        .schedule_preview(&media, Some(position), PositionSettle::Immediate, now)
        .unwrap();
    let old = first.preview.take_due_request(now).unwrap();
    let current = second.preview.take_due_request(now).unwrap();
    assert_eq!(old, current);
    let image = PreviewImage::from_rgba([1, 1], vec![255; 4]).unwrap();
    assert!(!second.settle_preview(first.session_id, old, Ok(image.clone())));
    assert!(matches!(
        second.preview.state(),
        PreviewState::Loading { .. }
    ));
    assert!(second.settle_preview(second.session_id, current, Ok(image)));

    let old = first.schedule_index(&media, position).unwrap().unwrap();
    let current = second.schedule_index(&media, position).unwrap().unwrap();
    assert_eq!(old, current);
    assert!(!second.settle_index(first.session_id, old, Err(FrameIndexError::Cancelled)));
    assert!(matches!(
        second.frame_navigator.state(),
        FrameIndexState::Loading { .. }
    ));
    second.settle_index(second.session_id, current, Err(FrameIndexError::Cancelled));
    assert!(matches!(
        second.frame_navigator.state(),
        FrameIndexState::Failed { .. }
    ));
    assert_eq!(second.selection.valid_position(&media), Some(position));
}

#[test]
fn position_edits_debounce_settle_and_retire_across_source_navigation() {
    use crate::{
        app::{Application, Operation},
        frame_capture::model::{FrameTimeBase, FrameTimestamp, ResolvedFramePosition},
    };
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/ffprobe/complete_inventory.json");
    let source = SourceIdentity::read(&path).unwrap();
    let mut media = parse_ffprobe_json(
        &path,
        include_bytes!("../../../tests/fixtures/ffprobe/complete_inventory.json"),
    )
    .unwrap();
    media.duration = Some(std::time::Duration::from_millis(1000));
    let mut app = Application::default();
    app.source.restore(source.clone(), media.clone());
    app.enter_workspace(Operation::FrameCapture);
    let session = app.source.session_id().unwrap();
    let now = Instant::now();
    assert_eq!(app.resume_frame_position(now), Some(now));
    let exact = ResolvedFramePosition::new(1001, FrameTimeBase::new(1, 30_000).unwrap())
        .unwrap()
        .into();
    app.source
        .frame_capture
        .as_mut()
        .unwrap()
        .set_position(&media, exact);
    let unchanged = exact.to_string();
    assert_eq!(
        app.edit_frame_position(
            session,
            Some(unchanged),
            None,
            PositionSettle::Debounced,
            now
        ),
        Some(now + PREVIEW_DEBOUNCE)
    );
    assert_eq!(
        app.frame_context().unwrap().1.valid_position(&media),
        Some(exact)
    );
    assert_eq!(
        app.edit_frame_position(session, None, None, PositionSettle::Immediate, now),
        Some(now)
    );
    let editor = app.source.frame_capture.as_mut().unwrap();
    let request = editor.preview.take_due_request(now).unwrap();
    assert_eq!(request.position, exact);
    let pixels = PreviewImage::from_rgba([1, 1], vec![255; 4]).unwrap();
    assert!(editor.settle_preview(session, request.clone(), Ok(pixels)));
    assert_eq!(
        app.edit_frame_position(
            session,
            Some("00:00:".into()),
            None,
            PositionSettle::Debounced,
            now
        ),
        None
    );
    assert!(
        app.frame_context()
            .unwrap()
            .1
            .valid_position(&media)
            .is_none()
    );
    assert_eq!(app.frame_context().unwrap().1.displayed_position(), exact);
    assert_eq!(
        app.frame_context()
            .unwrap()
            .1
            .preview
            .retained_image()
            .map(|(position, _)| position),
        Some(exact)
    );
    assert!(matches!(
        app.frame_context().unwrap().1.preview.state(),
        PreviewState::Idle
    ));
    assert_eq!(
        app.edit_frame_position(session, None, Some(999), PositionSettle::Immediate, now),
        Some(now)
    );
    assert_eq!(
        app.frame_context().unwrap().1.valid_position(&media),
        Some(FrameTimestamp::from_milliseconds(999).into())
    );
    assert_eq!(
        app.edit_frame_position(session, None, Some(1000), PositionSettle::Immediate, now),
        None
    );
    assert_eq!(
        app.frame_context().unwrap().1.timestamp_text(),
        "00:00:00.999"
    );
    for _ in 0..2 {
        assert!(app.select_operation(Operation::Remux));
        assert!(app.frame_context().is_none());
        assert_eq!(
            app.edit_frame_position(
                session,
                Some("00:00:00.500".into()),
                None,
                PositionSettle::Immediate,
                now
            ),
            None
        );
        assert!(app.select_operation(Operation::FrameCapture));
        assert_eq!(app.resume_frame_position(now), Some(now));
        assert_eq!(
            app.frame_context().unwrap().1.timestamp_text(),
            "00:00:00.999"
        );
    }
    app.close_source();
    app.source.restore(source, media);
    app.enter_workspace(Operation::FrameCapture);
    assert_ne!(app.source.session_id(), Some(session));
    assert_eq!(
        app.edit_frame_position(session, None, Some(900), PositionSettle::Immediate, now),
        None
    );
    assert_eq!(
        app.frame_context().unwrap().1.timestamp_text(),
        "00:00:00.000"
    );
    // No tool discovery: the foreground notification cannot launch a preview.
    assert!(!app.poll_frame_position(now, || panic!("unexpected preview wake")));
}
