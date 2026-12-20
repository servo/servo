// META: global=window,dedicatedworker
// META: script=/webcodecs/videoFrame-orientation-utils.js

runOrientationTests('createPattern()', (frame, orientation, description) => {
  const {width, height} = orientedSize(orientation);
  const ctx = new OffscreenCanvas(width, height).getContext('2d');
  ctx.fillStyle = ctx.createPattern(frame, 'no-repeat');
  ctx.fillRect(0, 0, width, height);
  verifyOrientedPixels(ctx.getImageData(0, 0, width, height).data, orientation, description);
});
