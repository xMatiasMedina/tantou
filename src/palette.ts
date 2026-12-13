// Ink colours offered for added text and drawing: dark enough to print well.
export const INK_COLORS = [
  ["#000000", "Black"],
  ["#1f3a93", "Blue"],
  ["#c42b1c", "Red"],
] as const;

/** Pen widths in points, with the size of the dot that previews each one. */
export const PEN_WIDTHS = [
  { width: 1, name: "Fine", dot: 4 },
  { width: 2, name: "Medium", dot: 7 },
  { width: 4, name: "Bold", dot: 11 },
] as const;
