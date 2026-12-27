import '@fontsource-variable/roboto'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { App } from './App.tsx'
import './styles.css'

// `styles.css` has what moves without an end stand still while somebody works
// in another window.
const away = (is: boolean) => document.documentElement.toggleAttribute('data-away', is)
addEventListener('focus', () => away(false))
addEventListener('blur', () => away(true))
away(!document.hasFocus())

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
