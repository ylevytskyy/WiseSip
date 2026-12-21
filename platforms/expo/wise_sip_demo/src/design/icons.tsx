import MaterialCommunityIcons from '@expo/vector-icons/MaterialCommunityIcons';
import { SymbolView, type SymbolViewProps } from 'expo-symbols';
import { Platform } from 'react-native';

/** One table: the SF Symbol the Swift views name, and the MaterialCommunityIcons glyph used off iOS. */
export const iconTable = {
  'phone.connection.fill': 'phone-in-talk',
  'person.fill': 'account',
  'key.fill': 'key',
  'server.rack': 'server',
  'exclamationmark.triangle.fill': 'alert',
  'exclamationmark.triangle': 'alert-outline',
  'video.fill': 'video',
  'video.slash.fill': 'video-off',
  'square.grid.3x3.fill': 'grid',
  'delete.left.fill': 'backspace',
  'ellipsis.circle': 'dots-horizontal-circle-outline',
  'arrow.up.right': 'arrow-top-right',
  'arrow.down.left': 'arrow-bottom-left',
  'phone.arrow.down.left': 'phone-incoming',
  'phone.down': 'phone-hangup-outline',
  'phone.down.fill': 'phone-hangup',
  'phone.fill': 'phone',
  'waveform': 'waveform',
  'doc.on.doc': 'content-copy',
  'trash': 'trash-can-outline',
  'antenna.radiowaves.left.and.right': 'access-point',
  'pause.fill': 'pause',
  'pause.circle.fill': 'pause-circle',
  'play.fill': 'play',
  'xmark.octagon.fill': 'close-octagon',
  'circle.fill': 'circle',
  'sidebar.left': 'dock-left',
  'sidebar.right': 'dock-right',
  'list.bullet.rectangle': 'format-list-bulleted-square',
  'mic.fill': 'microphone',
  'mic.slash.fill': 'microphone-off',
  'circle.grid.3x3.fill': 'dialpad',
  'arrow.triangle.merge': 'call-merge',
  'arrow.triangle.branch': 'call-split',
  'star.fill': 'star',
  'network': 'web',
  'person.2.fill': 'account-multiple',
  'person.2': 'account-multiple-outline',
  'rectangle.portrait.and.arrow.right': 'logout',
  'chevron.up.chevron.down': 'unfold-more-horizontal',
  'xmark.circle.fill': 'close-circle',
  'tag.fill': 'tag',
  'plus': 'plus',
  'minus': 'minus',
  'person.crop.circle.badge.plus': 'account-plus-outline',
  'terminal.fill': 'console',
  'checkmark': 'check',
  'chevron.left': 'chevron-left',
  'chevron.right': 'chevron-right',
} as const;

export type IconName = keyof typeof iconTable;

interface IconProps {
  name: IconName;
  size?: number;
  color: string;
  /** SF Symbol weight; ignored off iOS. */
  weight?: 'regular' | 'medium' | 'semibold' | 'bold';
}

export function Icon({ name, size = 14, color, weight = 'regular' }: IconProps) {
  if (Platform.OS === 'ios') {
    return <SymbolView name={name as SymbolViewProps['name']} size={size} tintColor={color} weight={weight} />;
  }
  return <MaterialCommunityIcons name={iconTable[name]} size={size} color={color} />;
}
