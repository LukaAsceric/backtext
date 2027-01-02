import React from 'react';
import ReactDOM from 'react-dom/client';
import './styles/tokens.css';
import './styles/app.css';
import './styles/shortcuts.css';
import './styles/settings-search.css';
import './styles/search-trash-export.css';
import './styles/meeting-header.css';
import './styles/task-edit.css';
import './styles/recipe-schedule.css';
import './styles/media-import.css';
import './styles/live-assist.css';
import { App } from './App';

ReactDOM.createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
