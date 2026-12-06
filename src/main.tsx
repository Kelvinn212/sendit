import { createRoot } from 'react-dom/client'
import '@fontsource-variable/inter/wght.css'
import App from './App'
import './styles/main.css'

const root = document.getElementById('root')
if (!root) throw new Error('Sendit root element is missing')
createRoot(root).render(<App />)
