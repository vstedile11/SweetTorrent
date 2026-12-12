import type { Config } from 'tailwindcss';

/**
 * A paleta inteira vive em CSS vars (src/styles/index.css). Cada cor é um
 * triple RGB — `rgb(var(--panel-rgb) / <alpha-value>)` — então `bg-panel-2/40`
 * continua funcionando e o tema claro só troca os triples, sem recompilar nada.
 */
const rgb = (name: string) => `rgb(var(--${name}-rgb) / <alpha-value>)`;

export default {
  content: ['./index.html', './src/**/*.{ts,tsx}'],
  theme: {
    extend: {
      fontFamily: {
        sans: ['Inter', '"DM Sans"', 'ui-sans-serif', 'system-ui', 'sans-serif'],

      },
      colors: {
        shell: rgb('shell'), // app background (deepest)
        surface: rgb('surface'), // sidebar surface (slightly above shell)
        panel: {
          DEFAULT: rgb('panel'), // data surfaces (graphite)
          2: rgb('panel-2'),
          3: rgb('panel-3'),
        },
        'row-hover': rgb('row-hover'),
        well: rgb('well'), // trilho fundo: barra de progresso, campos afundados
        edge: rgb('edge'), // borda interna do trilho
        line: rgb('line'),
        accent: {
          DEFAULT: rgb('accent'), // lilás (arcos do ícone)
          strong: rgb('accent-strong'), // violeta sólido p/ botões
          ink: rgb('accent-ink'), // texto na cor do acento
        },
        green: {
          DEFAULT: rgb('green'),
          ink: rgb('green-ink'),
        },
        coral: rgb('red'),
        red: { DEFAULT: rgb('red'), ink: rgb('red-ink') },
        amber: rgb('amber'),
        'amber-ink': rgb('amber-ink'),
        blue: rgb('blue'),
        danger: {
          fill: rgb('danger-fill'), // botão/aviso de perigo sólido
          wash: rgb('danger-wash'), // fundo de banner de erro
        },
        // realce/inverso: branco no escuro, tinta no claro
        hi: rgb('hi'),
        lo: rgb('lo'),
        paper: rgb('paper'), // texto de ênfase sobre painel
        'on-accent': rgb('on-accent'), // glifo sobre preenchimento do acento
        // texto
        fg: {
          DEFAULT: rgb('text'),
          hi: rgb('text-hi'),
          bright: rgb('text-bright'),
          muted: rgb('text-muted'),
          faint: rgb('text-faint'),
        },
      },
      borderRadius: {
        card: '16px',
        field: '12px',
      },
      boxShadow: {
        // elevated graphite card: top inner highlight + soft drop
        lift: 'var(--shadow-lift)',
        // floating sidebar: stronger ambient shadow
        float: 'var(--shadow-float)',
        modal: 'var(--shadow-modal)',
        pop: 'var(--shadow-pop)',
      },
    },
  },
  plugins: [],
} satisfies Config;
