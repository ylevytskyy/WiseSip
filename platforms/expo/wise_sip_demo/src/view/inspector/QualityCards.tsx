import { View } from 'react-native';
import { AppText, Card } from '../../design/components';
import { Icon, type IconName } from '../../design/icons';
import { withOpacity } from '../../design/palette';
import { useTheme } from '../../design/theme';
import { spacing } from '../../design/tokens';
import { t } from '../../l10n/strings';
import type { StatsView } from '../state';
import { SparkTile } from './Sparkline';

/** Foundation's ByteCountFormatter in binary style: whole KB, one decimal from MB on (a trailing ".0" dropped). */
export function formatBytes(bytes: number): string {
  if (bytes < 1024) return bytes + (bytes === 1 ? ' byte' : ' bytes');
  const units = ['KB', 'MB', 'GB', 'TB'];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1000 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  const text = unit === 0 ? String(Math.round(value)) : String(Math.round(value * 10) / 10);
  return text + ' ' + units[unit];
}

/** No call: what a call would carry (Swift MediaCard). */
export function MediaCard({ synthetic }: { synthetic: boolean }) {
  const theme = useTheme();
  const row = (symbol: IconName, tint: string, name: string, value: string) => (
    <View key={name} style={{ flexDirection: 'row', alignItems: 'center', gap: spacing.sm }}>
      <View style={{ width: 22, height: 22, borderRadius: 6, alignItems: 'center', justifyContent: 'center', backgroundColor: withOpacity(tint, 0.15) }}>
        <Icon name={symbol} size={10} color={tint} weight="bold" />
      </View>
      <AppText size={11.5} tone="secondary" style={{ paddingBottom: 2 }}>{name}</AppText>
      <View style={{ flex: 1, minWidth: spacing.xxs }} />
      <AppText size={11.5} weight="medium" lines={1} style={{ paddingBottom: 2 }}>{value}</AppText>
    </View>
  );
  return (
    <Card style={{ padding: spacing.md - 1, gap: spacing.sm }} >
      {row('video.fill', theme.cyan, t('inspectorMediaVideo'), 'H.264 · 640×480 · 15 fps')}
      {row('waveform', theme.violet, t('inspectorMediaAudio'), 'G.711 · 8 kHz')}
      {row(
        synthetic ? 'square.grid.3x3.fill' : 'camera.fill' as IconName,
        theme.green,
        t('inspectorMediaSource'),
        t(synthetic ? 'inspectorMediaSourceSynthetic' : 'inspectorMediaSourceDevices'),
      )}
      <AppText size={10.5} tone="tertiary" style={{ marginTop: 2, lineHeight: 13, paddingRight: 8 }}>{t('inspectorMediaIdleNote')}</AppText>
    </Card>
  );
}

const fixed = (value: number, digits: number) => value.toFixed(digits);

function Counter({ name, values }: { name: string; values: string[] }) {
  return (
    <View style={{ flexDirection: 'row', alignItems: 'center', gap: spacing.sm }}>
      <AppText size={10.5} tone="secondary" lines={1} style={{ lineHeight: 13 }}>{name}</AppText>
      <View style={{ flex: 1, minWidth: spacing.xxs }} />
      {values.map((value, i) => (
        <AppText key={i} size={10.5} weight="medium" digits lines={1} style={{ lineHeight: 13 }}>{value}</AppText>
      ))}
    </View>
  );
}

/** The running call in numbers (Swift StatsPanel): charts, then the counters. */
export function StatsPanel({ stats, video }: { stats: StatsView; video: boolean }) {
  const theme = useTheme();
  const latest = stats.rates[stats.rates.length - 1];
  const line = (pick: (r: StatsView['rates'][number]) => number) => stats.rates.map((r) => ({ x: r.second, y: pick(r) }));
  const c = stats.counters;
  return (
    <View style={{ gap: spacing.sm }} testID="stats-panel">
      {video ? (
        <View style={{ flexDirection: 'row', gap: spacing.sm }}>
          <SparkTile
            title={t('inspectorStatVideoOut')}
            value={latest ? fixed(latest.videoKbitOut, 0) : '–'}
            unit={t('inspectorUnitKbitPerSec')}
            tint={theme.cyan}
            series={[line((r) => r.videoKbitOut)]}
          />
          <SparkTile
            title={t('inspectorStatFramesInOut')}
            value={latest ? fixed(latest.fpsIn, 0) + ' · ' + fixed(latest.fpsOut, 0) : '–'}
            unit={t('inspectorUnitFps')}
            tint={theme.violet}
            series={[line((r) => r.fpsIn), line((r) => r.fpsOut)]}
          />
        </View>
      ) : null}
      <View style={{ flexDirection: 'row', gap: spacing.sm }}>
        <SparkTile
          title={t('inspectorStatAudioIn')}
          value={latest ? fixed(latest.audioPacketsIn, 0) : '–'}
          unit={t('inspectorUnitPktPerSec')}
          tint={theme.green}
          series={[line((r) => r.audioPacketsIn)]}
        />
        <SparkTile
          title={t('inspectorStatAudioLoss')}
          value={stats.totalLossPercent === undefined ? '–' : fixed(stats.totalLossPercent, 1)}
          unit={t('inspectorUnitPercent')}
          tint={(stats.totalLossPercent ?? 0) > 2 ? theme.red : theme.amber}
          series={[line((r) => r.lossPercent)]}
        />
      </View>
      {c ? (
        <Card style={{ padding: 9, gap: spacing.xxs }}>
          <Counter name={t('inspectorCounterAudioPackets')} values={['↑ ' + c.audioRtpSent, '↓ ' + c.audioRtpReceived, t('inspectorCounterLost', c.audioRtpLost)]} />
          {video ? (
            <>
              <Counter name={t('inspectorCounterVideoPackets')} values={['↑ ' + c.videoRtpSent, '↓ ' + c.videoRtpReceived]} />
              <Counter name={t('inspectorCounterPictures')} values={[t('inspectorCounterEnc', c.videoFramesEncoded), t('inspectorCounterDec', c.videoFramesDecoded)]} />
              <Counter name={t('inspectorCounterKeyframesPli')} values={[t('inspectorCounterKey', c.videoKeyframesSent), '↑ ' + c.videoPliSent, '↓ ' + c.videoPliReceived]} />
              <Counter name={t('inspectorCounterVideoSent')} values={[formatBytes(c.videoBytesSent)]} />
            </>
          ) : null}
        </Card>
      ) : null}
    </View>
  );
}
