/** Historical spellings of the built-in renderer used in saved chats and configurations. */
export function isA2uiName(name: string): boolean {
  const key = name.toLowerCase().replace(/[\s_-]+/g, '');
  return key === 'a2ui' || key === 'autovisualiser' || key === 'autovisualizer';
}
