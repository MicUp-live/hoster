/**
 * Light-dismiss fallback for `<dialog closedby="any">` on engines without native
 * `HTMLDialogElement.prototype.closedBy` support (e.g. WebKitGTK / Safari).
 */
export function attachLightDismissFallback(dialogEl) {
  if (!dialogEl || typeof HTMLDialogElement === 'undefined') return () => {}
  if ('closedBy' in HTMLDialogElement.prototype) return () => {}

  const onClick = (event) => {
    if (event.target !== dialogEl) return
    const rect = dialogEl.getBoundingClientRect()
    const isDialogContent =
      rect.top <= event.clientY &&
      event.clientY <= rect.top + rect.height &&
      rect.left <= event.clientX &&
      event.clientX <= rect.left + rect.width
    if (!isDialogContent) {
      dialogEl.close()
    }
  }

  dialogEl.addEventListener('click', onClick)
  return () => dialogEl.removeEventListener('click', onClick)
}
