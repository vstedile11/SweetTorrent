/**
 * Tema do app. A escolha é do usuário ('dark' | 'light' | 'system'); o que o
 * CSS precisa saber é o tema resolvido, que vai para `html[data-theme]` e para
 * os plugins via bridge. Nada aqui decide cor: só escolhe o conjunto de tokens.
 */
export type Theme = 'dark' | 'light' | 'system';
export type ResolvedTheme = 'dark' | 'light';

export const THEME_OPTIONS: Theme[] = ['system', 'dark', 'light'];
export const defaultTheme: Theme = 'dark';

export function normalizeTheme(value: unknown): Theme {
  return value === 'light' || value === 'system' ? value : 'dark';
}

/** Preferência do sistema operacional. Sem matchMedia (testes), escuro. */
export function systemTheme(): ResolvedTheme {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return 'dark';
  return window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
}

export function resolveTheme(theme: Theme): ResolvedTheme {
  return theme === 'system' ? systemTheme() : theme;
}

let resolved: ResolvedTheme = 'dark';

/** Tema pintado agora. Os plugins e a janela leem daqui, nunca da preferência. */
export function currentTheme(): ResolvedTheme {
  return resolved;
}

/** Aplica a preferência no documento. Devolve o tema resolvido. */
export function applyTheme(theme: Theme): ResolvedTheme {
  resolved = resolveTheme(theme);
  if (typeof document !== 'undefined') {
    document.documentElement.dataset.theme = resolved;
  }
  return resolved;
}

/**
 * Acompanha o sistema enquanto a preferência for 'system'. Devolve o asseio.
 * O navegador só dispara quando o tema do OS muda de verdade.
 */
export function watchSystemTheme(onChange: (theme: ResolvedTheme) => void): () => void {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return () => {};
  const query = window.matchMedia('(prefers-color-scheme: light)');
  const listener = () => onChange(query.matches ? 'light' : 'dark');
  query.addEventListener('change', listener);
  return () => query.removeEventListener('change', listener);
}
