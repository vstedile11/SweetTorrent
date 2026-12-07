import type { Config } from 'tailwindcss';

export default {
  content: ['./index.html', './src/**/*.{ts,tsx}'],
  theme: {
    extend: {
      fontFamily: {
        sans: ['Inter', '"DM Sans"', 'ui-sans-serif', 'system-ui', 'sans-serif'],
      },
      colors: {
        shell: '#0b0d11', // app background (deepest)
        surface: '#101319', // sidebar surface (slightly above shell)
        panel: {
          DEFAULT: '#161a21', // data surfaces (graphite)
          2: '#1c212a',
          3: '#232935',
        },
        line: '#272e39',
        accent: {
          DEFAULT: '#a78bfa', // lilás (arcos do ícone)
          strong: '#8b5cf6', // violeta sólido p/ botões
          soft: 'rgba(167,139,250,0.15)',
        },
        green: {
          DEFAULT: '#3ecf6a',
          soft: 'rgba(62,207,106,0.14)',
        },
        coral: '#f06d6d',
        amber: '#eab84f',
      },
      borderRadius: {
        card: '16px',
        field: '12px',
      },
      boxShadow: {
        // elevated graphite card: top inner highlight + soft drop
        lift: 'inset 0 1px 0 rgba(255,255,255,0.045), 0 12px 32px rgba(0,0,0,0.38)',
        // floating sidebar: stronger ambient shadow
        float: 'inset 0 1px 0 rgba(255,255,255,0.05), 0 18px 44px rgba(0,0,0,0.45)',
        modal: '0 24px 64px rgba(0,0,0,0.55)',
      },
    },
  },
  plugins: [],
} satisfies Config;
