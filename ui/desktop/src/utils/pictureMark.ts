/**
 * Marks an `<img>` as a picture a person may ask about or copy, and says where it came from: a
 * file, a website, or neither for one a tool returned. Its right-click menu reads the mark
 * (`components/pointedPicture.ts`), so an icon never gets one.
 */
export function pictureMark(from: { path?: string; url?: string } = {}) {
  return {
    'data-picture': '',
    'data-picture-path': from.path,
    'data-picture-url': from.url,
  } as const;
}
