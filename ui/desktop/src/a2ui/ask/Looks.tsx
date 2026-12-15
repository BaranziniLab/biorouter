import type { ReactNode } from 'react';
import type { Choice } from './ask';
import type { Sketch } from './types';

const base = <path d="M3 33.5h50" />;
const axes = <path d="M3 3v30.5h50" />;
const ground = 'var(--br-ask-look-ground)';

const dots = (points: number[][], r = 2, opacity = 0.7) =>
  points.map(([x, y]) => (
    <circle
      key={`${x} ${y}`}
      cx={x}
      cy={y}
      r={r}
      fill="currentColor"
      stroke="none"
      opacity={opacity}
    />
  ));

const bars = (heights: number[], width: number, gap: number, from: number) =>
  heights.map((height, i) => (
    <rect
      key={i}
      x={from + i * (width + gap)}
      y={33 - height}
      width={width}
      height={height}
      fill="currentColor"
      stroke="none"
      opacity=".55"
    />
  ));

/** The app's own small drawings. 56 by 36, in the ink of the tile they sit on. */
const DRAWINGS: Record<Sketch, ReactNode> = {
  bar: (
    <>
      {bars([18, 28, 13, 23], 8, 4, 7)}
      {base}
    </>
  ),
  histogram: (
    <>
      {bars([4, 10, 20, 28, 22, 12, 5], 6, 1, 4)}
      {base}
    </>
  ),
  line: (
    <>
      {base}
      <path d="M5 27 15 20 25 22 35 12 45 14 51 6" strokeWidth="1.75" />
    </>
  ),
  scatter: (
    <>
      {axes}
      {dots([
        [10, 27],
        [16, 23],
        [20, 26],
        [24, 18],
        [30, 20],
        [33, 13],
        [40, 14],
        [45, 7],
      ])}
    </>
  ),
  box: (
    <>
      {base}
      {[13, 28, 43].map((x, i) => (
        <g key={x}>
          <path d={`M${x} ${6 + i * 3}V${29 - i * 2}`} />
          <rect x={x - 5} y={11 + i * 3} width="10" height={11 - i} fill={ground} />
          <path d={`M${x - 5} ${16 + i * 3}h10`} strokeWidth="2" />
        </g>
      ))}
    </>
  ),
  heatmap: (
    <g fill="currentColor" stroke="none">
      {[0.75, 0.3, 0.15, 0.5, 0.4, 0.85, 0.25, 0.15, 0.15, 0.45, 0.7, 0.3].map((opacity, i) => (
        <rect
          key={i}
          x={6 + (i % 4) * 11.25}
          y={3 + Math.floor(i / 4) * 10.5}
          width="10.25"
          height="9.5"
          opacity={opacity}
        />
      ))}
    </g>
  ),
  volcano: (
    <>
      {base}
      {dots(
        [
          [22, 29],
          [25, 25],
          [28, 30],
          [31, 26],
          [34, 29],
          [20, 24],
          [36, 24],
        ],
        1.75,
        0.35
      )}
      {dots(
        [
          [8, 8],
          [12, 14],
          [16, 18],
          [40, 18],
          [45, 12],
          [49, 5],
          [43, 6],
        ],
        2,
        0.85
      )}
    </>
  ),
  survival: (
    <>
      {axes}
      <path d="M3 6h9v4h8v3h12v4h11v3h9" strokeWidth="1.75" />
      <path d="M3 6h6v7h7v6h9v5h10v4h9" strokeWidth="1.75" opacity=".5" />
    </>
  ),
  network: (
    <>
      <path d="M11 10 27 18 46 8M27 18 14 30M27 18 43 28" opacity=".6" />
      {dots(
        [
          [11, 10],
          [46, 8],
          [14, 30],
          [43, 28],
        ],
        3.25,
        1
      )}
      {dots([[27, 18]], 4.75, 1)}
    </>
  ),
  table: (
    <>
      <path d="M5 4.5h46M5 31.5h46" strokeWidth="1.5" />
      <path d="M5 11.5h46" opacity=".7" />
      <path
        d="M6 17.5h14M28 17.5h7M43 17.5h7M6 22h11M28 22h7M43 22h7M6 26.5h16M28 26.5h7M43 26.5h7"
        opacity=".55"
      />
    </>
  ),
};

export function Drawing({ sketch }: { sketch: Sketch }) {
  return (
    <svg
      viewBox="0 0 56 36"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.25"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {DRAWINGS[sketch]}
    </svg>
  );
}

/** Tiles to choose a look from. They are radios or checkboxes like the rows, drawn side by side. */
export function Looks({
  choices,
  many,
  name,
  picked,
  toggle,
  describedBy,
}: {
  choices: Choice[];
  many?: boolean;
  name: string;
  picked: string[];
  toggle(label: string): void;
  describedBy?: string;
}) {
  return (
    <div className="br-ask-looks">
      {choices.map(({ label, note, sketch }) => (
        <label key={label} className="br-ask-look">
          <input
            type={many ? 'checkbox' : 'radio'}
            name={name}
            checked={picked.includes(label)}
            aria-describedby={describedBy}
            onChange={() => toggle(label)}
          />
          {sketch && <Drawing sketch={sketch} />}
          <span>
            {label}
            {note && <small>{note}</small>}
          </span>
        </label>
      ))}
    </div>
  );
}
