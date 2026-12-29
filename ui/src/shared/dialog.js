/**
 * Light-dismiss fallback for `<dialog closedby="any">` on engines without native
 * `HTMLDialogElement.prototype.closedBy` support (e.g. WebKitGTK / Safari).
 */
export function attachLightDismissFallback(dialogEl) {
  if (!dialogEl || typeof HTMLDialogElement === 'undefined') return () => {}
  if ('closedBy' in HTMLDialogElement.prototype) return () => {}

  const isOutside = (event) => {
    const rect = dialogEl.getBoundingClientRect()
    return (
      event.clientX < rect.left ||
      event.clientX > rect.right ||
      event.clientY < rect.top ||
      event.clientY > rect.bottom
    )
  }

  let pressedOutside = false
  const onPointerDown = (event) => {
    pressedOutside = isOutside(event)
  }
  const onPointerUp = (event) => {
    if (pressedOutside && isOutside(event)) {
      dialogEl.close()
    }
    pressedOutside = false
  }

  dialogEl.addEventListener('pointerdown', onPointerDown)
  dialogEl.addEventListener('pointerup', onPointerUp)
  return () => {
    dialogEl.removeEventListener('pointerdown', onPointerDown)
    dialogEl.removeEventListener('pointerup', onPointerUp)
  }
}
