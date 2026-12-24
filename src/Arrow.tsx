const D = "M0 0V16.4L4.5 12.5L11.4 11.6Z";

/** Breeze's cursor: a plain pointer in the user's colour. A light rim and a
 * thin dark line keep it readable on any background. The very tip is at 0,0. */
export function Arrow() {
  return (
    <g className="arrow" transform="translate(3.4 3.9) scale(1.42)">
      <path className="line" d={D} />
      <path className="rim" d={D} />
      <path className="body" d={D} />
    </g>
  );
}
