import http from 'node:http'

/**
 * Local in-process mock `micup.live` REST API server obeying HC06/HC08 wire contracts
 * so Connected Mode vignettes exercise real `MicupClient`, outbox draining, 409 conflicts,
 * and presigned S3 songbook sync over HTTP.
 */
export async function startMockCloudServer() {
  const state = {
    queueVersion: 3,
    forceConflictOnNextReorder: false,
    offline: false,
    rejectPatStatus: null,
    lastUploadPayload: null,
    events: [
      {
        id: 'ev_neon_01',
        songbook_id: 'sb_neon_01',
        name: 'Saturday Night at Neon Lounge',
        venue_name: 'Neon Lounge',
        join_code: 'NEON42',
        status: 'active',
        rotation_mode: 'round_robin',
        auto_accept: true,
        allow_write_ins: false,
        allow_key_change: false,
        allow_song_replacement: false,
        max_active_per_singer: 27,
        submission_delay: 0,
        tip_url: '',
        kiosk_pin: '',
        singer_weights: {},
        blocked_singer_devices: ['dev_bad_actor_01'],
        queue_version: 3,
        current_round: 1,
        announcement: 'Welcome to Neon Lounge Karaoke!',
      },
    ],
    songbooks: [
      {
        id: 'sb_neon_01',
        name: 'The Neon Lounge Songbook',
        song_count: 3,
      },
    ],
    songbookSongs: [
      {
        id: 'trk_a1b2c3d4e5f60718293a4b5c',
        artist: 'Toto',
        title: 'Africa',
        genre: '80s',
        disc: 'SC8100-01',
        source: 'Sound Choice',
        location: 'D:/Karaoke/SC8100-01 - Toto - Africa.zip',
      },
      {
        id: 'trk_b2c3d4e5f60718293a4b5c6d',
        artist: 'Journey',
        title: 'Dont Stop Believin',
        genre: 'Rock',
        disc: 'CB5001-02',
        source: 'Chartbuster',
        location: 'D:/Karaoke/CB5001-02 - Journey - Dont Stop Believin.zip',
      },
    ],
    requests: [
      {
        id: 'req_alice_1',
        singer_name: 'Alice',
        song_id: 'trk_a1b2c3d4e5f60718293a4b5c',
        song_title: 'Africa',
        song_artist: 'Toto',
        status: 'accepted',
        rank: 1,
        round: 1,
        singer_turn: 1,
        key_change: 2,
        notes: 'Prefers Sound Choice',
        created_at: '2026-12-26T20:00:00Z',
      },
      {
        id: 'req_bob_2',
        singer_name: 'Bob',
        song_id: 'trk_b2c3d4e5f60718293a4b5c6d',
        song_title: 'Dont Stop Believin',
        song_artist: 'Journey',
        status: 'accepted',
        rank: 2,
        round: 1,
        singer_turn: 1,
        key_change: -1,
        created_at: '2026-12-26T20:01:00Z',
      },
      {
        id: 'req_charlie_pending',
        singer_name: 'Charlie',
        song_title: 'Jolene',
        song_artist: 'Dolly Parton',
        video_url: 'https://example.com/karaoke/jolene',
        status: 'pending',
        rank: 3,
        round: 1,
        singer_turn: 1,
        key_change: 0,
        created_at: '2026-12-26T20:02:00Z',
      },
    ],
  }

  let baseUrl = ''
  const server = http.createServer(async (req, res) => {
    const chunks = []
    for await (const c of req) chunks.push(c)
    const rawBody = Buffer.concat(chunks).toString('utf8')
    const jsonBody = rawBody ? (() => { try { return JSON.parse(rawBody) } catch { return {} } })() : {}
    const url = new URL(req.url, baseUrl || 'http://127.0.0.1')
    const p = url.pathname

    const send = (code, data, extraHeaders = {}) => {
      const payload = JSON.stringify(data)
      res.writeHead(code, { 'Content-Type': 'application/json', ...extraHeaders })
      res.end(payload)
    }

    if (state.offline) {
      res.destroy()
      return
    }
    if (state.rejectPatStatus === 401) {
      return send(401, { error: 'unauthorized', message: 'Token expired or revoked' })
    }
    if (state.rejectPatStatus === 403) {
      return send(403, {
        error: 'insufficient_scope',
        required_scope: 'events:write',
        message: 'PAT missing events:write scope',
      })
    }

    if (req.method === 'PUT' && p === '/s3-upload') {
      state.lastUploadPayload = rawBody
      res.writeHead(200)
      res.end()
      return
    }
    if (req.method === 'GET' && p === '/api/v1/events') {
      return send(200, { events: state.events })
    }
    if (req.method === 'POST' && p === '/api/v1/events') {
      const created = {
        id: `ev_new_${state.events.length + 1}`,
        songbook_id: jsonBody.songbook_id || 'sb_neon_01',
        name: jsonBody.name || 'New Cloud Show',
        venue_name: jsonBody.venue_name || '',
        join_code: 'LIVE88',
        status: 'active',
        rotation_mode: 'round_robin',
        auto_accept: false,
        allow_write_ins: true,
        allow_key_change: true,
        allow_song_replacement: false,
        max_active_per_singer: 2,
        submission_delay: 0,
        tip_url: '',
        kiosk_pin: '',
        singer_weights: {},
        blocked_singer_devices: [],
        queue_version: 1,
        current_round: 1,
        announcement: '',
      }
      state.events.push(created)
      return send(201, created)
    }
    const restartRoute = p.match(/^\/api\/v1\/events\/([^/]+)\/restart$/)
    if (restartRoute && req.method === 'POST') {
      const event = state.events.find((entry) => entry.id === restartRoute[1])
      if (!event) return send(404, { error: 'not_found' })
      if (jsonBody.clear_session) {
        state.requests = []
      }
      event.status = 'active'
      event.queue_version = ++state.queueVersion
      return send(200, event)
    }
    const eventRoute = p.match(/^\/api\/v1\/events\/([^/]+)$/)
    if (eventRoute) {
      const event = state.events.find((entry) => entry.id === eventRoute[1])
      if (!event) return send(404, { error: 'not_found' })
      if (req.method === 'GET') return send(200, event)
      if (req.method === 'PATCH') {
        state.lastPolicyPatch = jsonBody
        Object.assign(event, jsonBody)
        if (jsonBody.rotation_mode) {
          for (const request of state.requests) request.rank += 100
          event.queue_version = ++state.queueVersion
        }
        return send(200, event)
      }
    }
    if (req.method === 'GET' && p === '/api/v1/songbooks') {
      return send(200, { songbooks: state.songbooks })
    }
    if (req.method === 'GET' && p.endsWith('/songs')) {
      return send(200, state.songbookSongs)
    }
    if (req.method === 'POST' && p.endsWith('/import-uploads')) {
      return send(200, {
        upload_url: `${baseUrl}/s3-upload`,
        job: { id: 'job_01', status: 'pending' },
      })
    }
    if (req.method === 'POST' && p.endsWith('/complete')) {
      return send(200, { id: 'job_01', status: 'completed' })
    }
    if (req.method === 'GET' && p.includes('/import-jobs/')) {
      return send(200, { id: 'job_01', status: 'completed', imported_count: 2 })
    }
    if (req.method === 'GET' && p.endsWith('/requests')) {
      const since = Number(url.searchParams.get('since') || '0')
      if (since && since >= state.queueVersion) {
        res.writeHead(204, { 'X-Queue-Version': String(state.queueVersion) })
        res.end()
        return
      }
      return send(
        200,
        { queue_version: state.queueVersion, current_round: 1, requests: state.requests },
        { 'X-Queue-Version': String(state.queueVersion) }
      )
    }
    if (req.method === 'POST' && (p.endsWith('/requests/walkups') || p.endsWith('/requests'))) {
      const created = {
        id: jsonBody.request_id || `req_walkup_${state.requests.length + 1}`,
        singer_name: jsonBody.singer_name || 'Walk-Up',
        song_id: jsonBody.song_id || '',
        song_title: jsonBody.song_title || '',
        song_artist: jsonBody.song_artist || '',
        status: 'accepted',
        rank: state.requests.length + 1,
        round: 1,
        singer_turn: 1,
        key_change: jsonBody.key_change || 0,
        notes: jsonBody.notes || '',
        created_at: new Date().toISOString(),
      }
      state.requests.push(created)
      state.queueVersion += 1
      return send(201, created, { 'X-Queue-Version': String(state.queueVersion) })
    }
    if (req.method === 'POST' && p.endsWith('/defer')) {
      const parts = p.split('/')
      const reqId = parts[parts.length - 2]
      const idx = state.requests.findIndex((r) => r.id === reqId)
      if (idx === -1) return send(404, { error: 'not_found' })
      const [moved] = state.requests.splice(idx, 1)
      state.requests.splice(Math.min(idx + 3, state.requests.length), 0, moved)
      state.requests.forEach((r, i) => { r.rank = i + 1 })
      state.queueVersion += 1
      return send(200, moved, { 'X-Queue-Version': String(state.queueVersion) })
    }
    if (req.method === 'PATCH' && p.includes('/requests/')) {
      const reqId = p.split('/').pop()
      const found = state.requests.find((r) => r.id === reqId)
      if (!found) return send(404, { error: 'not_found' })
      if (jsonBody.status) found.status = jsonBody.status
      if (jsonBody.decline_reason) found.decline_reason = jsonBody.decline_reason
      if (jsonBody.played_disc) found.played_disc = jsonBody.played_disc
      if (jsonBody.played_brand) found.played_brand = jsonBody.played_brand
      if (jsonBody.singer_name !== undefined) found.singer_name = jsonBody.singer_name
      if (jsonBody.song_title !== undefined) found.song_title = jsonBody.song_title
      if (jsonBody.song_artist !== undefined) found.song_artist = jsonBody.song_artist
      if (jsonBody.key_change !== undefined) found.key_change = jsonBody.key_change
      state.queueVersion += 1
      return send(200, found, { 'X-Queue-Version': String(state.queueVersion) })
    }
    if (req.method === 'POST' && p.endsWith('/requests/reorder')) {
      if (state.forceConflictOnNextReorder) {
        state.forceConflictOnNextReorder = false
        state.queueVersion += 1
        return send(
          409,
          {
            error: 'queue_version_conflict',
            expected_queue_version: jsonBody.expected_queue_version,
            current_queue_version: state.queueVersion,
          },
          { 'X-Queue-Version': String(state.queueVersion) }
        )
      }
      const order = Array.isArray(jsonBody.order) ? jsonBody.order : []
      order.forEach((id, i) => {
        const r = state.requests.find((x) => x.id === id)
        if (r) r.rank = i + 1
      })
      state.queueVersion += 1
      return send(
        200,
        { status: 'reordered', queue_version: state.queueVersion, order },
        { 'X-Queue-Version': String(state.queueVersion) }
      )
    }
    send(404, { error: 'not_found', path: p })
  })

  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve))
  const { port } = server.address()
  baseUrl = `http://127.0.0.1:${port}`
  return {
    baseUrl,
    apiBaseUrl: `${baseUrl}/api/v1`,
    state,
    close: () => new Promise((resolve) => server.close(resolve)),
  }
}
