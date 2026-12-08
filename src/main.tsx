import React from 'react';
import ReactDOM from 'react-dom/client';
import App from './App';
import { engineApi, isDesktop } from './lib/engine';
import './styles/index.css';

ReactDOM.createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);

// A janela nasce oculta para o WebView2 não piscar branco. Dois rAF garantem
// que o primeiro frame do React já foi pintado antes de aparecer.
if (isDesktop()) {
  requestAnimationFrame(() => {
    requestAnimationFrame(() => {
      void engineApi.ready().catch(() => {
        /* o Rust tem um fallback de visibilidade */
      });
    });
  });
}
