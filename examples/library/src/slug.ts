export interface SlugOptions {
  /** What stands between the words. Default `-`. */
  separator?: string;
}

/** `Hello, World!` as `hello-world`. */
export function slug(text: string, { separator = '-' }: SlugOptions = {}): string {
  return text.toLowerCase().match(/[\p{L}\p{N}]+/gu)?.join(separator) ?? '';
}
