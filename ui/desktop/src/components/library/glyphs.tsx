import type { ReactNode } from 'react';
import type { LibraryKind } from './types';

// The section headings' drawings, one for each category a page files its listings under. An item
// never wears one: its icon is its maker's (`icons/PackageIcon.tsx`), or its kind's plain mark.
export const glyphs = new Map<string, ReactNode>([
  [
    'atom',
    <>
      <circle cx="8" cy="8" r=".625" fill="currentColor" />
      <path d="M13.125 13.125c1.275 -1.269 .013 -4.6 -2.812 -7.437 -2.825 -2.825 -6.169 -4.088 -7.437 -2.812 -1.275 1.269 -.012 4.6 2.813 7.438 2.825 2.825 6.169 4.088 7.438 2.813Z" />
      <path d="M10.313 10.313c2.825 -2.837 4.088 -6.169 2.813 -7.437 -1.269 -1.275 -4.6 -.012 -7.437 2.813 -2.825 2.838 -4.088 6.169 -2.812 7.438 1.269 1.275 4.6 .013 7.438 -2.812Z" />
    </>,
  ],
  [
    'bell',
    <>
      <path d="M1.75 13.25h12.5" />
      <path d="M2.25 13c2.75 0 3.25-9.5 5.75-9.5s3 9.5 5.75 9.5" />
    </>,
  ],
  [
    'book',
    <>
      <path d="M8 4.875v8.75" />
      <path d="M2.375 11.75a.625 .625 0 0 1 -.625 -.625V3a.625 .625 0 0 1 .625 -.625h3.125a2.5 2.5 0 0 1 2.5 2.5 2.5 2.5 0 0 1 2.5 -2.5h3.125a.625 .625 0 0 1 .625 .625v8.125a.625 .625 0 0 1 -.625 .625h-3.75a1.875 1.875 0 0 0 -1.875 1.875 1.875 1.875 0 0 0 -1.875 -1.875z" />
    </>,
  ],
  [
    'brain',
    <>
      <path d="M8 3.5V13" />
      <path d="M8 3.5C7.4 2.5 5.6 2.3 4.9 3.6 3.5 3.6 2.6 5 3.1 6.2 2 6.9 1.9 8.9 3 9.7c-.4 1.6.9 3.1 2.5 2.9.6 1.1 1.8 1.3 2.5.4" />
      <path d="M8 3.5c.6-1 2.4-1.2 3.1.1 1.4 0 2.3 1.4 1.8 2.6 1.1.7 1.2 2.7.1 3.5.4 1.6-.9 3.1-2.5 2.9-.6 1.1-1.8 1.3-2.5.4" />
      <path d="M3.1 6.2c.7.6 1.6.7 2.4.4M12.9 6.2c-.7.6-1.6.7-2.4.4M5.5 12.6c-.4-.8-.2-1.6.5-2.1M10.5 12.6c.4-.8.2-1.6-.5-2.1" />
    </>,
  ],
  [
    'briefcase',
    <>
      <path d="M10.5 13V3a1.25 1.25 0 0 0 -1.25 -1.25h-2.5a1.25 1.25 0 0 0 -1.25 1.25v10" />
      <rect width="12.5" height="8.75" x="1.75" y="4.25" rx="1.25" />
    </>,
  ],
  [
    'cells',
    <>
      <circle cx="5" cy="5.5" r="3" />
      <circle cx="11.25" cy="6.25" r="2.5" />
      <circle cx="8.25" cy="11.5" r="2.5" />
    </>,
  ],
  [
    'chart-bar',
    <>
      <path d="M2.375 2.375v10a1.25 1.25 0 0 0 1.25 1.25h10" />
      <path d="M11.75 11.125V6.125" />
      <path d="M8.625 11.125V3.625" />
      <path d="M5.5 11.125v-1.875" />
    </>,
  ],
  [
    'code',
    <>
      <path d="M10.5 11.75l3.75 -3.75 -3.75 -3.75" />
      <path d="M5.5 4.25l-3.75 3.75 3.75 3.75" />
    </>,
  ],
  [
    'database',
    <>
      <ellipse cx="8" cy="3.625" rx="5.625" ry="1.875" />
      <path d="M2.375 3.625V12.375A5.625 1.875 0 0 0 13.625 12.375V3.625" />
      <path d="M2.375 8A5.625 1.875 0 0 0 13.625 8" />
    </>,
  ],
  [
    'flask',
    <>
      <path d="M6.75 1.75v4.704a1.25 1.25 0 0 1 -.132 .56L3.45 13.344a.625 .625 0 0 0 .563 .906h7.975a.625 .625 0 0 0 .563 -.906l-3.168 -6.329A1.25 1.25 0 0 1 9.25 6.454V1.75" />
      <path d="M5.813 1.75h4.375" />
      <path d="M4.875 10.5h6.25" />
    </>,
  ],
  [
    'globe',
    <>
      <circle cx="8" cy="8" r="6.25" />
      <path d="M8 1.75a9.063 9.063 0 0 0 0 12.5 9.063 9.063 0 0 0 0 -12.5" />
      <path d="M1.75 8h12.5" />
    </>,
  ],
  [
    'graph',
    <>
      <circle cx="4" cy="4.25" r="1.75" />
      <circle cx="12" cy="5.75" r="1.75" />
      <circle cx="6.5" cy="12" r="1.75" />
      <path d="M5.72 4.57L10.28 5.43M4.54 5.92L5.96 10.33M10.85 7.06L7.65 10.69" />
    </>,
  ],
  [
    'helix',
    <>
      <path d="M4 2c0 3 8 3 8 6s-8 3-8 6M12 2c0 3-8 3-8 6s8 3 8 6" />
      <path d="M5.5 3.5h5M4.75 8h6.5M5.5 12.5h5" />
    </>,
  ],
  [
    'molecule',
    <>
      <path d="M8 3.5l4.33 2.5v5L8 13.5 3.67 11V6z" />
      <path d="M8 3.5V1.75M12.33 11l1.6.92M3.67 11l-1.6.92" />
    </>,
  ],
  [
    'pen',
    <>
      <path d="M8 13h5.625" />
      <path d="M10.735 2.764a.625 .625 0 0 1 1.876 1.876L5.105 12.147a1.25 1.25 0 0 1 -.534 .316l-1.795 .524a.313 .313 0 0 1 -.387 -.387l.524 -1.795a1.25 1.25 0 0 1 .316 -.534z" />
    </>,
  ],
  [
    'pipeline',
    <>
      <circle cx="3.25" cy="8" r="1.5" />
      <rect x="6.25" y="6.25" width="3.5" height="3.5" rx=".75" />
      <circle cx="12.75" cy="8" r="1.5" />
      <path d="M4.75 8h1.5M9.75 8h1.5" />
    </>,
  ],
  [
    'scan',
    <>
      <path d="M2.375 4.875V3.625a1.25 1.25 0 0 1 1.25 -1.25h1.25" />
      <path d="M11.125 2.375h1.25a1.25 1.25 0 0 1 1.25 1.25v1.25" />
      <path d="M13.625 11.125v1.25a1.25 1.25 0 0 1 -1.25 1.25h-1.25" />
      <path d="M4.875 13.625H3.625a1.25 1.25 0 0 1 -1.25 -1.25v-1.25" />
      <path d="M4.875 8h6.25" />
    </>,
  ],
  [
    'shield-check',
    <>
      <path d="M13 8.625c0 3.125 -2.187 4.688 -4.787 5.594a.625 .625 0 0 1 -.419 -.006C5.188 13.313 3 11.75 3 8.625V4.25a.625 .625 0 0 1 .625 -.625c1.25 0 2.813 -.75 3.9 -1.7a.731 .731 0 0 1 .95 0C9.569 2.881 11.125 3.625 12.375 3.625a.625 .625 0 0 1 .625 .625z" />
      <path d="M6.125 8l1.25 1.25 2.5 -2.5" />
    </>,
  ],
  [
    'stethoscope',
    <>
      <path d="M7.375 1.75v1.25" />
      <path d="M3.625 1.75v1.25" />
      <path d="M3.625 2.375H3a1.25 1.25 0 0 0 -1.25 1.25v2.5a3.75 3.75 0 0 0 7.5 0V3.625a1.25 1.25 0 0 0 -1.25 -1.25h-.625" />
      <path d="M5.5 9.875a3.75 3.75 0 0 0 7.5 0v-1.875" />
      <circle cx="13" cy="6.75" r="1.25" />
    </>,
  ],
]);
export const categories: Record<LibraryKind, Record<string, string>> = {
  extension: {
    'Genomics & omics': 'helix',
    'Clinical data': 'stethoscope',
    'Knowledge graphs': 'graph',
    'Lab & ELN': 'flask',
    'Chemistry & structure': 'molecule',
    Imaging: 'scan',
    Productivity: 'briefcase',
    Literature: 'book',
    Code: 'code',
    'Web & browser': 'globe',
    'Compute & workflows': 'pipeline',
  },
  // The topics of `skillTopics.json`, in the order the page lists them.
  skill: {
    'Research & literature': 'book',
    'Writing & publishing': 'pen',
    'Figures & documents': 'chart-bar',
    'Statistics & study design': 'bell',
    'Data & machine learning': 'database',
    'Sequencing & genomics': 'helix',
    'Omics & single-cell': 'cells',
    'Lab, proteins & drugs': 'flask',
    'Clinical & health': 'stethoscope',
    'Imaging & neuroscience': 'brain',
    'Math & physical sciences': 'atom',
    'Code & computing': 'code',
    'Privacy, safety & compliance': 'shield-check',
  },
  workflow: {
    Clinical: 'stethoscope',
    Genomics: 'helix',
    Literature: 'book',
    Visualization: 'chart-bar',
  },
};
