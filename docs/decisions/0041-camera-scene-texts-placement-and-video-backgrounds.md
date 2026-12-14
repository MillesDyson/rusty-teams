---
status: proposed
date: 2026-12-14
superseded-by:
---

# ADR 0041: Camera scene: texts, moving yourself and video backgrounds

## Context

Teams offers background blur, background images and a few effects. It has no way to put text over your video, to move or shrink yourself in the frame, or to use a looping video as a background. Users asked for a light version of what OBS does, done inside the meeting from the camera menu. A full scene compositor with sources, layers and transitions is out of scope.

This feature is not in Teams. `GUARDRAILS.md` allows our own features when they do not change what other people see from Teams itself: others see an ordinary camera stream.

Options were:

- Run a virtual camera (v4l2loopback, OBS) outside the app. That needs a system driver and does not work the same on all three platforms.
- Compose in the app, on the frame we already send, after the segmentation mask and the background stage.

## Decision

- The scene is composed in the camera effects stage (`crates/calling/src/scene.rs`, `effects.rs`), so the frame that is sent and the self view show the same picture:
  - **Placement**: the person and their mask are scaled and moved together (`place_person`), then the background stage fills the rest. Where the person used to be, the camera picture stays, so a blurred background stays the blurred room. Placement needs a background (blur, image or video): without a mask there is nothing to cut out. Auto framing is off while the person is placed.
  - **Texts**: up to 8 texts, drawn once per change with resvg into a premultiplied RGBA overlay 720 pixels tall with the camera frame's shape (`crates/app-base/src/camera_scene.rs`), and blended last. The camera thread only blends a cached picture. The editor canvas takes the same shape from the live frame, so a 4:3 camera gets unstretched texts.
  - **Video backgrounds**: an own background whose file is a video loops silently through libmpv (ADR 0038), on the app side (`crates/app/src/background_video.rs`). Its frames go into a `BackgroundFeed` that the background stage reads like a still picture. It plays only while a camera reads the feed and stops 2 seconds after. It is offered only when libmpv loads.
- Edited in the meeting from the camera menu, "Edit scene...", as a call side panel with a 16:9 canvas over the live self view: drag to move, drag the corner to resize, a text field and colours for the selected text, the background picker. Settings > Devices shows the same editor.
- With texts in the scene the self view is not mirrored, so the texts read the right way round.
- Stored in the local database only (`call_camera_scene`, the background in `call_background`). Nothing goes to Teams.

## Consequences

- Others see the result as normal video. No driver, no virtual camera.
- Video backgrounds need libmpv. Without it, "Add image or video..." stays "Add image...".
- libmpv decodes the clip at its own frame rate (up to 1280 pixels on the long edge); about 15 frames a second go to the camera, and each is scaled to the camera size on the CPU. A frame that already has the camera size is copied as it is. A decoder-side frame-rate cap is left for later: the rotation filter already owns mpv's `vf` chain.
- With blur as the background, a moved person leaves the blurred room behind, including a blurred copy of where they sat. Picking an image or video avoids that.
- Not done: images or logos as layers, more than one person, transitions, per-text fonts.
