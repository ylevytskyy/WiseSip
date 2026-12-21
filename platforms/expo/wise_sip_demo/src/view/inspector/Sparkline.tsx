import { createElement, useId, useState } from 'react';
import { Platform, View } from 'react-native';
import { AppText, Card } from '../../design/components';
import { withOpacity } from '../../design/palette';
import { useTheme } from '../../design/theme';
import { spacing } from '../../design/tokens';

export interface ChartPoint {
  x: number;
  y: number;
}

/** The seconds a chart spans: what there is, at least five of them (Swift SparkTile.window). */
export function chartWindow(series: ChartPoint[][]): [number, number] {
  const xs = series.flatMap((points) => points.map((p) => p.x));
  if (xs.length === 0) return [0, 5];
  const first = Math.min(...xs);
  return [first, Math.max(Math.max(...xs), first + 5)];
}

/**
 * Every series in pixels of a width x height box. One y scale for all: zero at the bottom, the largest value at the
 * top (Swift chartYScale includesZero); a chart that is all zero draws on the middle line.
 */
export function chartPoints(series: ChartPoint[][], box: { width: number; height: number }): ChartPoint[][] {
  const [from, to] = chartWindow(series);
  const ys = series.flatMap((points) => points.map((p) => p.y));
  const low = Math.min(0, ...ys);
  const high = Math.max(0, ...ys);
  return series.map((points) =>
    points.map((p) => ({
      x: ((p.x - from) / (to - from)) * box.width,
      y: high === low ? box.height / 2 : box.height * (1 - (p.y - low) / (high - low)),
    })),
  );
}

/** Where zero lies in the box: the bottom, or the middle line of a chart that is all zero (the area is drawn down to it). */
export function chartBaseline(series: ChartPoint[][], box: { height: number }): number {
  const ys = series.flatMap((points) => points.map((p) => p.y));
  return Math.min(0, ...ys) === Math.max(0, ...ys) ? box.height / 2 : box.height;
}

/** A monotone cubic path through the points (Swift .monotone interpolation), as SVG path data. */
function monotonePath(points: ChartPoint[]): string {
  const n = points.length;
  if (n === 0) return '';
  const f = (v: number) => Math.round(v * 100) / 100;
  if (n === 1) return 'M' + f(points[0].x) + ',' + f(points[0].y);
  const dx = points.slice(1).map((p, i) => p.x - points[i].x);
  const slope = points.slice(1).map((p, i) => (dx[i] === 0 ? 0 : (p.y - points[i].y) / dx[i]));
  const tangent = points.map((_, i) => {
    if (i === 0) return slope[0];
    if (i === n - 1) return slope[n - 2];
    return slope[i - 1] * slope[i] <= 0 ? 0 : (slope[i - 1] + slope[i]) / 2;
  });
  for (let i = 0; i < n - 1; i++) {
    if (slope[i] === 0) {
      tangent[i] = 0;
      tangent[i + 1] = 0;
      continue;
    }
    const a = tangent[i] / slope[i];
    const b = tangent[i + 1] / slope[i];
    const norm = Math.hypot(a, b);
    if (norm > 3) {
      tangent[i] = (3 * a * slope[i]) / norm;
      tangent[i + 1] = (3 * b * slope[i]) / norm;
    }
  }
  let d = 'M' + f(points[0].x) + ',' + f(points[0].y);
  for (let i = 0; i < n - 1; i++) {
    const h = dx[i] / 3;
    d += ' C' + f(points[i].x + h) + ',' + f(points[i].y + tangent[i] * h) + ' ' + f(points[i + 1].x - h) + ',' + f(points[i + 1].y - tangent[i + 1] * h) + ' ' + f(points[i + 1].x) + ',' + f(points[i + 1].y);
  }
  return d;
}

const CHART_HEIGHT = 30;
const BOX = { width: 100, height: CHART_HEIGHT };

/**
 * The chart under a figure: the first series filled and drawn solid, further ones dashed. On the web it is one inline
 * SVG; elsewhere columns stand in until the native drawing library arrives (milestone 4).
 */
function Chart({ series, tint }: { series: ChartPoint[][]; tint: string }) {
  const theme = useTheme();
  const id = useId().replace(/[^a-zA-Z0-9]/g, '');
  const [width, setWidth] = useState(0);
  if (Platform.OS === 'web') {
    const drawn = chartPoints(series, BOX);
    const baseline = chartBaseline(series, BOX);
    const svg = (type: string, props: object, ...children: unknown[]) => createElement(type, props, ...(children as []));
    const area = drawn[0]?.length > 1 ? monotonePath(drawn[0]) + ' L' + drawn[0][drawn[0].length - 1].x + ',' + baseline + ' L' + drawn[0][0].x + ',' + baseline + ' Z' : '';
    return (
      <View testID="spark" style={{ height: CHART_HEIGHT }} accessibilityElementsHidden>
        {svg(
          'svg',
          { width: '100%', height: CHART_HEIGHT, viewBox: '0 0 ' + BOX.width + ' ' + BOX.height, preserveAspectRatio: 'none', style: { display: 'block', overflow: 'visible' } },
          svg(
            'defs',
            {},
            svg('linearGradient', { id, x1: 0, y1: 0, x2: 0, y2: 1 }, svg('stop', { offset: '0%', stopColor: tint, stopOpacity: 0.35 }), svg('stop', { offset: '100%', stopColor: tint, stopOpacity: 0 })),
          ),
          area ? svg('path', { d: area, fill: 'url(#' + id + ')', stroke: 'none' }) : null,
          ...drawn.map((points, i) =>
            points.length > 1
              ? svg('path', {
                  key: i,
                  d: monotonePath(points),
                  fill: 'none',
                  stroke: i === 0 ? tint : withOpacity(theme.secondary, 0.65),
                  strokeWidth: 1.5,
                  strokeLinecap: 'round',
                  strokeDasharray: i === 0 ? undefined : '3 3',
                  vectorEffect: 'non-scaling-stroke',
                })
              : null,
          ),
        )}
      </View>
    );
  }
  const drawn = chartPoints(series, { width: Math.max(width, 1), height: CHART_HEIGHT })[0] ?? [];
  const baseline = chartBaseline(series, BOX);
  return (
    <View testID="spark" style={{ height: CHART_HEIGHT }} onLayout={(e) => setWidth(e.nativeEvent.layout.width)}>
      {drawn.map((p, i) => (
        <View key={i} style={{ position: 'absolute', left: p.x - 1, top: Math.min(p.y, baseline), width: 2, height: Math.abs(baseline - p.y), backgroundColor: withOpacity(tint, 0.25), borderTopWidth: 1.5, borderTopColor: tint }} />
      ))}
    </View>
  );
}

/** One figure with the last minute of it drawn underneath (Swift SparkTile). */
export function SparkTile({ title, value, unit, tint, series, testID }: {
  title: string;
  value: string;
  unit: string;
  tint: string;
  /** One line per series; the first is filled. */
  series: ChartPoint[][];
  testID?: string;
}) {
  return (
    <Card style={{ flex: 1, paddingHorizontal: 9, paddingTop: spacing.sm - 1, paddingBottom: spacing.xs - 1 }}>
      <View testID={testID} style={{ gap: 2 }}>
        <AppText size={10} weight="medium" tone="secondary" lines={1} style={{ lineHeight: 12 }}>{title}</AppText>
        <View style={{ flexDirection: 'row', alignItems: 'baseline', gap: 3, marginTop: 0.5 }}>
          <AppText size={17} weight="semibold" rounded digits lines={1} tracking={0.33} style={{ lineHeight: 20 }}>{value}</AppText>
          <AppText size={9.5} weight="medium" tone="secondary" lines={1}>{unit}</AppText>
        </View>
        <View style={{ marginTop: 0.5 }}>
          <Chart series={series} tint={tint} />
        </View>
      </View>
    </Card>
  );
}
