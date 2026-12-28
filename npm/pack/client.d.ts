// Types for what a program built with rkp can import and use: `"types": ["@rathkit/pack/client"]` in the compilerOptions of tsconfig.json. (With
// `vite/client` there, this is not needed.)

interface ImportMetaEnv {
  readonly [name: string]: any;
  readonly MODE: string;
  readonly DEV: boolean;
  readonly PROD: boolean;
  readonly SSR: boolean;
  readonly BASE_URL: string;
}

interface ImportMeta {
  readonly env: ImportMetaEnv;
  /** With `rkp serve` only, so ask first: `if (import.meta.hot)`. */
  readonly hot?: {
    readonly data: any;
    accept(): void;
    accept(callback: (module: any) => void): void;
    accept(dependency: string, callback: (module: any) => void): void;
    accept(dependencies: readonly string[], callback: (modules: any[]) => void): void;
    dispose(callback: (data: any) => void): void;
    prune(callback: (data: any) => void): void;
    decline(): void;
    invalidate(message?: string): void;
    on(event: string, callback: (data: any) => void): void;
    off(event: string, callback: (data: any) => void): void;
    send(event: string, data?: any): void;
  };
}

// CSS modules: the names of the file's classes.
declare module '*.module.css' {
  const classes: { readonly [name: string]: string };
  export default classes;
}
declare module '*.css' {}

// Files: their address.
declare module '*.svg' { const address: string; export default address; }
declare module '*.png' { const address: string; export default address; }
declare module '*.jpg' { const address: string; export default address; }
declare module '*.jpeg' { const address: string; export default address; }
declare module '*.gif' { const address: string; export default address; }
declare module '*.webp' { const address: string; export default address; }
declare module '*.avif' { const address: string; export default address; }
declare module '*.ico' { const address: string; export default address; }
declare module '*.bmp' { const address: string; export default address; }
declare module '*.woff' { const address: string; export default address; }
declare module '*.woff2' { const address: string; export default address; }
declare module '*.ttf' { const address: string; export default address; }
declare module '*.otf' { const address: string; export default address; }
declare module '*.eot' { const address: string; export default address; }
declare module '*.mp3' { const address: string; export default address; }
declare module '*.mp4' { const address: string; export default address; }
declare module '*.webm' { const address: string; export default address; }
declare module '*.ogg' { const address: string; export default address; }
declare module '*.wav' { const address: string; export default address; }
declare module '*.pdf' { const address: string; export default address; }
declare module '*.wasm' { const address: string; export default address; }
declare module '*?url' { const address: string; export default address; }

// Text.
declare module '*.txt' { const text: string; export default text; }
declare module '*.md' { const text: string; export default text; }
declare module '*.html' { const text: string; export default text; }
declare module '*?raw' { const text: string; export default text; }

// Workers.
declare module '*?worker' { const create: new (options?: { name?: string }) => Worker; export default create; }
declare module '*?sharedworker' { const create: new (options?: { name?: string }) => SharedWorker; export default create; }
