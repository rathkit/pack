import { lazy, Suspense, useState } from 'react';
import styles from './App.module.css';
import logo from './logo.svg';

// Goes to a file of its own, which is loaded when it is first shown.
const About = lazy(() => import('./About'));

export function App() {
  const [open, setOpen] = useState(false);
  return (
    <main className={styles.main}>
      <img src={logo} alt="A blue circle" width="32" />
      <button onClick={() => setOpen(!open)}>{open ? 'Hide' : 'About'}</button>
      <Suspense fallback="Loading">{open && <About />}</Suspense>
    </main>
  );
}
