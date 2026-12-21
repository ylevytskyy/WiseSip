import { useState } from 'react';
import { View } from 'react-native';
import { LinearGradient } from 'expo-linear-gradient';
import { Avatar, AppText, Chip } from '../../design/components';
import { Icon } from '../../design/icons';
import { useTheme } from '../../design/theme';
import { radius } from '../../design/tokens';
import { t } from '../../l10n/strings';
import { Peer } from '../../model/peer';
import type { CallRowView, ViewState } from '../state';
import { statusChip } from './CallRow';
import { tileGap, tileLayout } from './tileLayout';
import { useVideoViews } from './videoViews';

function hsb(h: number, s: number, v: number): string {
  const f = (n: number) => {
    const k = (n + h * 6) % 6;
    return Math.round((v - v * s * Math.max(0, Math.min(k, 4 - k, 1))) * 255);
  };
  return 'rgb(' + f(5) + ',' + f(3) + ',' + f(1) + ')';
}

const hues = [0.58, 0.08, 0.35, 0.8];

/** The stand-in far-end picture of a preview call: a big digit on a vertical gradient (Swift PhoneModel.previewPicture, 640x480). */
function PreviewPicture({ index, height }: { index: number; height: number }) {
  const hue = hues[index % 4];
  const font = (height * 220) / 480;
  return (
    <LinearGradient
      colors={[hsb(hue, 0.6, 0.9), hsb(hue, 0.8, 0.35)]}
      start={{ x: 0.5, y: 0 }}
      end={{ x: 0.5, y: 1 }}
      style={{ position: 'absolute', left: 0, top: 0, right: 0, bottom: 0, alignItems: 'center', justifyContent: 'center' }}
    >
      <AppText size={font} weight="bold" color="rgba(255,255,255,0.85)" style={{ fontWeight: '800', lineHeight: font * 1.2 }}>
        {String(index + 1)}
      </AppText>
    </LinearGradient>
  );
}

function CallTile({ row, index, hasPicture, isFocus, width, height }: {
  row: CallRowView; index: number; hasPicture: boolean; isFocus: boolean; width: number; height: number;
}) {
  const theme = useTheme();
  const views = useVideoViews();
  const peer = new Peer(row.peer);
  const [chipKey, chipTint] = statusChip(row, theme);
  const shown = hasPicture && row.video && row.mode !== 'held' && !row.remoteHeld;
  const border = isFocus ? theme.cyan : 'rgba(255,255,255,0.18)';
  return (
    <View
      testID="call-tile"
      accessibilityLabel={peer.name + ', ' + row.accountLabel + ', ' + t(chipKey)}
      style={{ width, height, borderRadius: radius.md, overflow: 'hidden', backgroundColor: 'rgba(0,0,0,0.55)', alignItems: 'center', justifyContent: 'center' }}
    >
      {shown && views && row.callId ? (
        <views.Remote callId={row.callId} style={{ position: 'absolute', left: 0, top: 0, right: 0, bottom: 0 }} />
      ) : shown ? (
        <PreviewPicture index={index} height={height} />
      ) : (
        <View testID="tile-avatar">
          <Avatar peer={peer} size={Math.max(28, Math.min(width, height) * 0.38)} />
        </View>
      )}
      <View
        style={{
          position: 'absolute', left: 6, bottom: 6, maxWidth: width - 12, paddingHorizontal: 8, paddingVertical: 4, gap: 1,
          borderRadius: 8, backgroundColor: 'rgba(0,0,0,0.6)',
        }}
      >
        <AppText size={12} weight="semibold" color="white" lines={1}>{peer.name}</AppText>
        <AppText size={10} color="rgba(255,255,255,0.75)" lines={1}>{row.accountLabel}</AppText>
      </View>
      <View style={{ position: 'absolute', right: 6, top: 6, paddingHorizontal: 7, paddingVertical: 3, borderRadius: 999, backgroundColor: 'rgba(0,0,0,0.8)' }}>
        <Chip text={t(chipKey)} tint={chipTint} />
      </View>
      {isFocus ? (
        <View testID="focus-star" style={{ position: 'absolute', left: 6, top: 6, padding: 6, borderRadius: 999, backgroundColor: 'rgba(0,0,0,0.6)' }}>
          <Icon name="star.fill" size={12} color={theme.cyan} weight="bold" />
        </View>
      ) : null}
      <View
        pointerEvents="none"
        style={{ position: 'absolute', left: 0, top: 0, right: 0, bottom: 0, borderRadius: radius.md, borderWidth: isFocus ? 2.5 : 1, borderColor: border }}
      />
    </View>
  );
}

/** A tile for each active call, once two or more have video (Swift CallTilesView); the focus call's tile has a ring and a star. */
export function CallTiles({ state }: { state: ViewState }) {
  const [size, setSize] = useState({ width: 0, height: 0 });
  const { call } = state;
  const tiles = call.tiles.flatMap((tile, index) => {
    const row = call.rows.find((r) => r.id === tile.id);
    return row ? [{ row, index, hasPicture: tile.hasPicture }] : [];
  });
  const layout = tileLayout(tiles.length, size);
  const lines: (typeof tiles)[] = [];
  for (let start = 0; start < tiles.length; start += layout.columns) lines.push(tiles.slice(start, start + layout.columns));
  return (
    <View
      style={{ flex: 1, alignItems: 'center', justifyContent: 'center', gap: tileGap }}
      onLayout={(e) => setSize({ width: e.nativeEvent.layout.width, height: e.nativeEvent.layout.height })}
    >
      {size.width > 0
        ? lines.map((line) => (
            <View key={line[0].row.id} style={{ flexDirection: 'row', gap: tileGap }}>
              {line.map(({ row, index, hasPicture }) => (
                <CallTile
                  key={row.id} row={row} index={index} hasPicture={hasPicture} isFocus={row.id === call.focusId}
                  width={layout.tile.width} height={layout.tile.height}
                />
              ))}
            </View>
          ))
        : null}
    </View>
  );
}
