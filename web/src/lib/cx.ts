/** Class names joined, leaving out the missing ones (a CSS module's class is `string | undefined` to TypeScript). */
export function cx(...names: (string | undefined | false | null)[]): string {
  return names.filter((n) => typeof n === 'string' && n !== '').join(' ')
}
