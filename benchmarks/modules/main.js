import { answer } from './state.js';
const { format } = await import('./format.js');
document.querySelector('h1').textContent = format(answer);
