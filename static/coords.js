/**
 * Converts a browser pointer click on a rendered PDF page <img> into
 * normalized top-left coordinates (0.0..=1.0) independent of viewport zoom.
 */
export function clickToNormalizedCoords(event, imgElement) {
  const rect = imgElement.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) {
    return { norm_x: 0, norm_y: 0 };
  }
  return {
    norm_x: Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width)),
    norm_y: Math.min(1, Math.max(0, (event.clientY - rect.top) / rect.height)),
  };
}

/**
 * Nudges a normalized coordinate by an exact delta in PDF points.
 */
export function nudgeNormalizedByPoints(field, dxPt, dyPt, pageWidthPt, pageHeightPt) {
  const nextX = Math.min(1, Math.max(0, field.norm_x + dxPt / pageWidthPt));
  // dyPt > 0 moves visually down in top-left normalized UI coordinates.
  const nextY = Math.min(1, Math.max(0, field.norm_y + dyPt / pageHeightPt));
  return { norm_x: nextX, norm_y: nextY };
}

