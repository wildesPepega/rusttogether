// Geometry and small drawings for the seasonal effects. A ledge is a card on the page:
// its size (w, h), centre (cx, cy), tilt (angle) and corner radius.

/** Page position to a ledge's own: x along its top edge, y above (negative) or below it. */
export function toLedge(l, x, y) {
  const cos = Math.cos(-l.angle);
  const sin = Math.sin(-l.angle);
  const dx = x - l.cx;
  const dy = y - l.cy;
  return { x: dx * cos - dy * sin + l.w / 2, y: dx * sin + dy * cos + l.h / 2 };
}

/** How far a rounded corner has dropped at x. */
export function drop(l, x) {
  const d = Math.min(x, l.w - x);
  return d >= l.radius ? 0 : l.radius - Math.sqrt(Math.max(0, l.radius ** 2 - (l.radius - d) ** 2));
}

export function dot(ctx, x, y, r) {
  ctx.beginPath();
  ctx.arc(x, y, r, 0, 6.3);
  ctx.fill();
  ctx.stroke();
}

/** A bat around the origin, `size` = half the wingspan, `flap` from -1 to 1. Fills with the current color. */
export function batShape(ctx, size, flap) {
  const tip = -flap * size * 0.55;
  ctx.beginPath();
  for (const side of [-1, 1]) {
    const x = (v) => side * v * size;
    ctx.moveTo(0, -size * 0.12);
    ctx.quadraticCurveTo(x(0.45), tip - size * 0.35, x(1), tip);
    ctx.quadraticCurveTo(x(0.8), tip * 0.6 + size * 0.02, x(0.68), tip * 0.5 + size * 0.24);
    ctx.quadraticCurveTo(x(0.5), tip * 0.3 + size * 0.04, x(0.34), size * 0.26);
    ctx.quadraticCurveTo(x(0.18), size * 0.12, 0, size * 0.3);
  }
  ctx.fill();
  ctx.beginPath();
  ctx.ellipse(0, size * 0.04, size * 0.15, size * 0.27, 0, 0, 6.3);
  ctx.moveTo(-size * 0.14, -size * 0.1);
  ctx.lineTo(-size * 0.12, -size * 0.36);
  ctx.lineTo(0, -size * 0.2);
  ctx.lineTo(size * 0.12, -size * 0.36);
  ctx.lineTo(size * 0.14, -size * 0.1);
  ctx.fill();
}
