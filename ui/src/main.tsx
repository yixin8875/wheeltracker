import React from 'react';
import ReactDOM from 'react-dom/client';
import App from './App';
import { desktop } from './lib';
import { initTheme } from './theme';
import './index.css';

const agent = navigator.platform || navigator.userAgent;
document.documentElement.dataset.os = /Mac|iPhone|iPad/.test(agent) ? 'macos' : /Win/.test(agent) ? 'windows' : 'linux';
document.documentElement.dataset.shell = desktop ? 'desktop' : 'web';

initTheme();

ReactDOM.createRoot(document.getElementById('root')!).render(<React.StrictMode><App/></React.StrictMode>);
