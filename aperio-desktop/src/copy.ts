/** Puts text on the clipboard. The webview of a Mac may have no
 *  `navigator.clipboard` for a page that did not come over https, and takes a
 *  selection instead. */
export async function copyText(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text)
  } catch {
    const box = document.createElement('textarea')
    box.value = text
    box.style.position = 'fixed'
    box.style.opacity = '0'
    document.body.append(box)
    box.select()
    const copied = document.execCommand('copy')
    box.remove()
    if (!copied) throw new Error('the system did not take the text')
  }
}
