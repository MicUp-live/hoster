const canvasCache = new WeakMap()

function getCanvasBuffers(canvas, width, height) {
  let entry = canvasCache.get(canvas)
  if (!entry || entry.width !== width || entry.height !== height) {
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width
      canvas.height = height
    }
    const ctx = canvas.getContext('2d')
    if (!ctx) return null
    const imageData = ctx.createImageData(width, height)
    const clutBytes = new Uint8Array(68)
    entry = {
      width,
      height,
      ctx,
      imageData,
      out32: new Uint32Array(imageData.data.buffer),
      clutBytes,
      clut32: new Uint32Array(clutBytes.buffer),
    }
    canvasCache.set(canvas, entry)
  }
  return entry
}

/**
 * Paints a CD+G frame payload onto a 2D canvas without per-frame heap allocations.
 * Supports compact base64 indexed packets (68-byte 17-entry RGBA CLUT + width*height indices)
 * as well as legacy raw RGBA arrays.
 */
export function drawCdgFrame(canvas, payload, width = 300, height = 216) {
  if (!canvas || !payload) return
  const buf = getCanvasBuffers(canvas, width, height)
  if (!buf) return

  if (typeof payload === 'string') {
    let bin
    try {
      bin = atob(payload)
    } catch {
      return
    }
    const pixelCount = width * height
    if (bin.length !== 68 + pixelCount) return
    const { clutBytes, clut32, out32, imageData, ctx } = buf
    for (let i = 0; i < 68; i += 1) {
      clutBytes[i] = bin.charCodeAt(i)
    }
    for (let i = 0; i < pixelCount; i += 1) {
      const idx = bin.charCodeAt(68 + i)
      out32[i] = idx < 17 ? clut32[idx] : 0
    }
    ctx.putImageData(imageData, 0, 0)
    return
  }

  if (payload.length === width * height * 4) {
    buf.imageData.data.set(payload)
    buf.ctx.putImageData(buf.imageData, 0, 0)
  }
}
