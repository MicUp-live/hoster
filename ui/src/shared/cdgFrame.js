/**
 * Paints a CD+G frame payload onto a 2D canvas.
 * Supports compact base64 indexed packets (68-byte 17-entry RGBA CLUT + width*height indices)
 * as well as legacy raw RGBA arrays.
 */
export function drawCdgFrame(canvas, payload, width = 300, height = 216) {
  if (!canvas || !payload) return
  if (canvas.width !== width || canvas.height !== height) {
    canvas.width = width
    canvas.height = height
  }
  const ctx = canvas.getContext('2d')
  if (!ctx) return

  if (typeof payload === 'string') {
    const bin = atob(payload)
    const pixelCount = width * height
    if (bin.length !== 68 + pixelCount) return
    const clutBytes = new Uint8Array(68)
    for (let i = 0; i < 68; i += 1) {
      clutBytes[i] = bin.charCodeAt(i)
    }
    const clut32 = new Uint32Array(clutBytes.buffer)
    const imageData = ctx.createImageData(width, height)
    const out32 = new Uint32Array(imageData.data.buffer)
    for (let i = 0; i < pixelCount; i += 1) {
      const idx = bin.charCodeAt(68 + i)
      out32[i] = idx < 17 ? clut32[idx] : 0
    }
    ctx.putImageData(imageData, 0, 0)
    return
  }

  if (payload.length === width * height * 4) {
    ctx.putImageData(new ImageData(new Uint8ClampedArray(payload), width, height), 0, 0)
  }
}
