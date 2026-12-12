import type { CSSProperties } from 'react';
import { BookOpen, BarChart3, Clock, Globe, Plug, Power, Sparkles, Star, Tag } from 'lucide-react';
import { ShieldPulse } from './icons/ShieldPulse';

type IconComp = typeof Plug;

/** Mapa legado (compat): nomes embutidos no app aceitos quando o plugin não traz asset próprio. */
const LEGACY_ICONS: Record<string, IconComp> = {
  book: BookOpen,
  chart: BarChart3,
  clock: Clock,
  globe: Globe,
  power: Power,
  shield: ShieldPulse,
  sparkles: Sparkles,
  star: Star,
  tag: Tag,
};

/**
 * Ícone de contribuição de plugin.
 * - `iconUrl` (data URI resolvido a partir do pacote do plugin) tem prioridade: renderiza como
 *   máscara com `currentColor` (seguro, sem executar SVG; herda cor/hover do botão).
 * - Senão, tenta nome legado embutido no app (compat).
 * - Fallback: Plug genérico.
 */
export function PluginIcon({
  icon,
  iconUrl,
  size = 15,
  className,
}: {
  icon: string;
  iconUrl?: string;
  size?: number;
  className?: string;
}) {
  if (iconUrl) {
    const style: CSSProperties = {
      width: size,
      height: size,
      display: 'inline-block',
      flexShrink: 0,
      backgroundColor: 'currentColor',
      WebkitMaskImage: `url("${iconUrl}")`,
      WebkitMaskSize: 'contain',
      WebkitMaskRepeat: 'no-repeat',
      WebkitMaskPosition: 'center',
      maskImage: `url("${iconUrl}")`,
      maskSize: 'contain',
      maskRepeat: 'no-repeat',
      maskPosition: 'center',
    };
    return <span aria-hidden="true" className={className} style={style} />;
  }
  const Icon = LEGACY_ICONS[icon] ?? Plug;
  return <Icon size={size} className={className} aria-hidden="true" />;
}
