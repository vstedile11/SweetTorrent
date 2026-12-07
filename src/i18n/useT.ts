import { useAppStore } from '../store/appStore';
import { getMessages, type Locale, type Messages } from './index';

export function useLocale(): Locale {
  return useAppStore((s) => s.ui.language);
}

export function useT(): Messages {
  const locale = useAppStore((s) => s.ui.language);
  return getMessages(locale);
}
