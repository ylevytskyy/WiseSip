export interface TileLayout {
  columns: number;
  tile: { width: number; height: number };
}

export const tileGap = 10;
const aspect = 4 / 3;

/**
 * The number of columns that gives the biggest 4:3 tiles in `size`, and the tile. A column count with at most a tenth smaller
 * tiles and fewer empty places wins (four tiles are two by two, not three and one). Ported from Swift CallTilesView.layout.
 */
export function tileLayout(count: number, size: { width: number; height: number }): TileLayout {
  if (count <= 0 || size.width <= 0 || size.height <= 0) return { columns: 1, tile: { width: 1, height: 1 } };
  const options = Array.from({ length: count }, (_, i) => {
    const columns = i + 1;
    const rows = Math.ceil(count / columns);
    const width = (size.width - tileGap * (columns - 1)) / columns;
    const height = (size.height - tileGap * (rows - 1)) / rows;
    return { columns, fitted: Math.min(width, height * aspect), empty: rows * columns - count };
  });
  const biggest = Math.max(...options.map((o) => o.fitted));
  const pick = options
    .filter((o) => o.fitted >= biggest * 0.9)
    .sort((a, b) => a.empty - b.empty || a.columns - b.columns)[0];
  return {
    columns: pick.columns,
    tile: { width: Math.max(1, Math.floor(pick.fitted)), height: Math.max(1, Math.floor(pick.fitted / aspect)) },
  };
}
