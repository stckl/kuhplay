/**
 * KuhPlay – Companion-Modul (Bitfocus Companion)
 *
 * Spricht das TCP-JSON-lines-Protokoll der KuhPlay-App (Default-Port 9999):
 *   Companion → App:  {"action":"go"} / {"action":"go_to","cue":"5.1"} / …
 *   App → Companion:  {"type":"status",…} / {"type":"cue_started",…} / …
 *
 * Eine Nachricht pro Zeile (\n-getrennt), siehe src/remote/companion.rs.
 * Die App schickt mindestens 1×/s einen Status-Snapshot (alle Cues des
 * aktiven Carts, laufende Cues mit verstrichener Zeit); dazwischen rechnet
 * das Modul die Laufzeiten lokal weiter, damit Countdowns flüssig laufen.
 */

const { InstanceBase, InstanceStatus, runEntrypoint, TCPHelper, combineRgb } = require('@companion-module/base')

/** Status-Werte der App (CueStatus, Debug-Format). */
const CUE_STATES = [
	{ id: 'Standby', label: 'Bereit (Standby)' },
	{ id: 'PreWait', label: 'Pre-Wait' },
	{ id: 'Playing', label: 'Läuft' },
	{ id: 'Paused', label: 'Pausiert' },
	{ id: 'PostWait', label: 'Post-Wait' },
	{ id: 'Completed', label: 'Abgelaufen' },
	{ id: 'Stopped', label: 'Gestoppt' },
]
const ACTIVE_STATES = new Set(['PreWait', 'Playing', 'Paused', 'PostWait'])
const TICK_MS = 250

const rgb = (r, g, b) => (combineRgb ? combineRgb(r, g, b) : (r << 16) | (g << 8) | b)
const GREEN = rgb(46, 204, 113)
const ORANGE = rgb(230, 126, 34)
const RED = rgb(192, 57, 43)
const BLACK = rgb(0, 0, 0)
const WHITE = rgb(255, 255, 255)

/** Millisekunden → "m:ss" (bzw. "h:mm:ss"); unbekannt → "--:--". */
function fmtTime(ms) {
	if (ms === null || ms === undefined || !isFinite(ms)) return '--:--'
	const total = Math.max(0, Math.round(ms / 1000))
	const h = Math.floor(total / 3600)
	const m = Math.floor((total % 3600) / 60)
	const s = String(total % 60).padStart(2, '0')
	return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${s}` : `${m}:${s}`
}

/**
 * Fortlaufende Frame-Nummer → "HH:MM:SS:FF" (Drop-Frame: "HH:MM:SS;FF").
 * `nominal` = Zählbasis (24/25/30), bei Drop-Frame werden zu Beginn jeder
 * Minute (außer jeder zehnten) die Nummern 00 und 01 übersprungen.
 */
function fmtFrames(frames, nominal, drop) {
	let n = Math.max(0, Math.floor(frames))
	if (drop) {
		const perMinute = 60 * nominal - 2
		const perTen = 10 * perMinute + 2
		const tens = Math.floor(n / perTen)
		const rest = n % perTen
		n += 18 * tens
		if (rest > 2) n += 2 * Math.floor((rest - 2) / perMinute)
	}
	const f = n % nominal
	const secs = Math.floor(n / nominal)
	const p = (x) => String(x).padStart(2, '0')
	const sep = drop ? ';' : ':'
	return `${p(Math.floor(secs / 3600) % 24)}:${p(Math.floor(secs / 60) % 60)}:${p(secs % 60)}${sep}${p(f)}`
}

/** Millisekunden + fps → "HH:MM:SS:FF" (ältere App-Versionen ohne Frames). */
function fmtTc(ms, fps) {
	return fmtFrames(Math.floor((ms * fps) / 1000), fps, false)
}

/**
 * Timecode-Info der App, auf jetzt hochgerechnet. `sinceMs` = Zeit seit dem
 * Status-Snapshot. Liefert { running, text, fps } oder null.
 */
function tcAt(info, sinceMs, runningNow) {
	if (!info) return null
	const nominal = info.fps || 25
	if (info.rate) {
		const ahead = runningNow ? ((info.age_ms || 0) + sinceMs) / 1000 : 0
		const frames = info.frames + Math.floor(ahead * info.rate)
		return { running: runningNow, text: fmtFrames(frames, nominal, !!info.drop), fps: info.fps_label || String(nominal) }
	}
	const ms = runningNow ? info.ms + (info.age_ms || 0) + sinceMs : info.ms
	return { running: runningNow, text: fmtTc(ms, nominal), fps: String(nominal) }
}
const TC_TIMEOUT_MS = 1500 // ohne neuen Timecode so lange → "steht"
const OUTPUT_MODES = { off: 'Aus', preview: 'Vorschau', displays: 'Vollbild' }

/** Cue-Nummer → gültiger Variablen-Teil ("5.1" → "5_1"). */
const varKey = (number) => String(number).replace(/[^A-Za-z0-9]/g, '_')

class KuhPlayInstance extends InstanceBase {
	constructor(internal) {
		super(internal)
		this.config = {}
		this.socket = undefined
		this.status = null // letzter RemoteStatus-Snapshot der App
		this.statusAt = 0 // Zeitpunkt des Snapshots (für lokale Hochrechnung)
		this.cues = new Map() // Cue-Nummer → CueInfo (aktiver Cart)
		this.running = new Map() // Cue-ID → RunningCue (bzw. {id, number, name})
		this.lastStarted = null // ID des zuletzt gestarteten Cues
		this.localStart = new Map() // Cue-ID → Startzeit (falls die App keine Laufzeit kennt)
		this.cueListKey = '' // Fingerabdruck der Cue-Liste (Definitionen neu?)
		this.routes = [] // Output Routes mit Testbild-Zustand
		this.routeKey = ''
		this.rxBuffer = ''
		this.ticker = undefined
		this.lastEvent = ''
		this.lastError = ''
	}

	async init(config) {
		this.config = config
		this.updateDefinitions()
		this.setVariableValues({ connected: 'no', last_event: '', last_error: '' })
		this.connect()
		this.ticker = setInterval(() => this.tick(), TICK_MS)
	}

	async configUpdated(config) {
		this.config = config
		this.connect()
	}

	async destroy() {
		if (this.ticker) clearInterval(this.ticker)
		this.ticker = undefined
		if (this.socket) {
			this.socket.destroy()
			this.socket = undefined
		}
	}

	// ---------------------------------------------------------------- Verbindung

	connect() {
		if (this.socket) {
			this.socket.destroy()
			this.socket = undefined
		}
		this.setConnected(false)
		if (!this.config.host) {
			this.updateStatus(InstanceStatus.BadConfig, 'Host fehlt in der Konfiguration')
			return
		}
		const port = this.config.port || 9999
		this.rxBuffer = ''
		this.updateStatus(InstanceStatus.Connecting)
		this.socket = new TCPHelper(this.config.host, port)

		this.socket.on('connect', () => {
			this.lastError = ''
			this.setVariableValues({ last_error: '' })
			this.updateStatus(InstanceStatus.Ok)
			this.setConnected(true)
			this.sendCommand({ action: 'get_status' })
		})
		this.socket.on('error', (err) => {
			this.updateStatus(InstanceStatus.ConnectionFailure, String(err))
			this.setConnected(false)
			this.log('error', `TCP-Fehler: ${err}`)
		})
		this.socket.on('end', () => {
			this.updateStatus(InstanceStatus.Disconnected)
			this.setConnected(false)
		})
		this.socket.on('data', (data) => this.handleData(data))
	}

	setConnected(yes) {
		this.connected = yes
		if (!yes) {
			// Ohne Verbindung keine veralteten "läuft"-Anzeigen.
			this.running.clear()
			this.status = null
		}
		this.setVariableValues({ connected: yes ? 'yes' : 'no' })
		this.checkFeedbacks()
	}

	/** Zerlegt den TCP-Stream in JSON-Zeilen und verteilt die Events. */
	handleData(data) {
		this.rxBuffer += data.toString('utf8')
		let idx
		while ((idx = this.rxBuffer.indexOf('\n')) >= 0) {
			const line = this.rxBuffer.slice(0, idx).trim()
			this.rxBuffer = this.rxBuffer.slice(idx + 1)
			if (!line) continue
			let ev
			try {
				ev = JSON.parse(line)
			} catch {
				this.log('warn', `ungültige Zeile von KuhPlay: ${line}`)
				continue
			}
			this.handleEvent(ev)
		}
	}

	handleEvent(ev) {
		const label = (id) => {
			const c = this.cueById(id)
			return c ? `${c.number} ${c.name}`.trim() : id
		}
		switch (ev.type) {
			case 'status':
				this.applyStatus(ev)
				return
			case 'cue_started':
				this.running.set(ev.id, { id: ev.id, number: ev.number, name: ev.name, status: 'Playing', elapsed_ms: 0 })
				this.localStart.set(ev.id, Date.now())
				this.lastStarted = ev.id
				this.setCueStatus(ev.id, 'Playing')
				this.event(`Gestartet: ${ev.number} ${ev.name}`.trim())
				break
			case 'cue_paused':
				this.setCueStatus(ev.id, 'Paused')
				this.event(`Pausiert: ${label(ev.id)}`)
				break
			case 'cue_resumed':
				this.setCueStatus(ev.id, 'Playing')
				this.event(`Fortgesetzt: ${label(ev.id)}`)
				break
			case 'cue_finished':
				this.running.delete(ev.id)
				this.setCueStatus(ev.id, 'Completed')
				this.event(`Beendet: ${label(ev.id)}`)
				break
			case 'cue_stopped':
				this.running.delete(ev.id)
				this.setCueStatus(ev.id, 'Stopped')
				this.event(`Gestoppt: ${label(ev.id)}`)
				break
			case 'cue_error':
				this.running.delete(ev.id)
				this.lastError = `${label(ev.id)}: ${ev.message}`
				this.setVariableValues({ last_error: this.lastError })
				this.log('warn', `Cue-Fehler ${this.lastError}`)
				break
			case 'error':
				this.lastError = ev.message || 'Fehler'
				this.setVariableValues({ last_error: this.lastError })
				this.log('warn', `KuhPlay: ${this.lastError}`)
				break
			case 'panicked':
				this.running.clear()
				this.event('Panic')
				break
			case 'standby_changed':
				this.setVariableValues({ standby_number: ev.number, standby_name: ev.name })
				break
			case 'show_mode_changed':
				if (this.status) this.status.show_mode = ev.enabled
				this.setVariableValues({ show_mode: ev.enabled ? 'An' : 'Aus' })
				break
			default:
				// playhead_moved / pong: kommt mit dem nächsten Status-Snapshot.
				return
		}
		this.updateRunningVariables()
		this.checkFeedbacks()
	}

	event(text) {
		this.lastEvent = text
		this.setVariableValues({ last_event: text })
	}

	// ------------------------------------------------------------------ Zustand

	applyStatus(s) {
		this.status = s
		this.statusAt = Date.now()
		this.cues = new Map((s.cues || []).map((c) => [c.number, c]))
		this.running = new Map((s.running || []).map((c) => [c.id, c]))
		for (const id of this.running.keys()) if (!this.localStart.has(id)) this.localStart.set(id, Date.now())
		for (const id of [...this.localStart.keys()]) if (!this.running.has(id)) this.localStart.delete(id)
		if (this.lastStarted && !this.running.has(this.lastStarted)) this.lastStarted = null

		// Cue-Liste geändert → Dropdowns und Cue-Variablen neu definieren.
		const key = (s.cues || []).map((c) => `${c.number}\u0000${c.name}`).join('\u0001')
		if (key !== this.cueListKey) {
			this.cueListKey = key
			this.updateDefinitions()
		}

		const carts = s.carts || []
		const values = {
			show_name: s.show_name || '',
			show_mode: s.show_mode ? 'An' : 'Aus',
			active_cart: String((s.active_cart ?? 0) + 1),
			active_cart_name: s.active_cart_name || '',
			cart_count: String(carts.length),
			cart_names: carts.map((c) => c.name).join(', '),
			cue_count: String((s.cues || []).length),
			playhead: String(s.playhead ?? 0),
			standby_number: s.standby ? s.standby.number : '',
			standby_name: s.standby ? s.standby.name : '',
			standby_armed: s.standby ? (s.standby.armed ? 'yes' : 'no') : '',
		}
		// Nächster Cue nach dem Standby (Listenreihenfolge).
		const list = s.cues || []
		const sbIdx = s.standby ? list.findIndex((c) => c.id === s.standby.id) : -1
		const after = sbIdx >= 0 ? list[sbIdx + 1] : undefined
		values.next_number = after ? after.number : ''
		values.next_name = after ? after.name : ''
		const ph = list[s.playhead ?? -1]
		values.playhead_number = ph ? ph.number : ''
		values.playhead_name = ph ? ph.name : '(Ende)'
		values.playhead_position = list.length ? `${Math.min((s.playhead ?? 0) + 1, list.length)}/${list.length}` : ''
		this.routes = s.routes || []
		const onRoutes = this.routes.filter((r) => r.test_pattern)
		values.test_pattern = s.test_grid ? 'An' : 'Aus'
		values.test_pattern_routes = onRoutes.map((r) => r.name).join(', ')
		values.route_names = this.routes.map((r) => r.name).join(', ')
		const routeKey = this.routes.map((r) => r.name).join('\u0001')
		if (routeKey !== this.routeKey) {
			this.routeKey = routeKey
			this.updateDefinitions()
		}
		values.output_mode = OUTPUT_MODES[s.output_mode] || s.output_mode || ''
		this.setVariableValues(values)
		this.updateRunningVariables()
		this.updateTimecodeVariables()
		this.checkFeedbacks()
	}

	/** Eingehender Timecode, zwischen den Snapshots lokal weitergezählt. */
	timecodeNow() {
		const tc = this.status && this.status.timecode
		if (!tc) return null
		const since = Date.now() - this.statusAt
		return tcAt(tc, since, tc.age_ms + since < TC_TIMEOUT_MS)
	}

	/** Ausgehender Timecode (Generator), lokal weitergezählt, solange er läuft. */
	timecodeOutNow() {
		const tc = this.status && this.status.timecode_out
		if (!tc) return null
		return tcAt(tc, Date.now() - this.statusAt, !!tc.running)
	}

	updateTimecodeVariables() {
		const tc = this.timecodeNow()
		const running = !!(tc && tc.running)
		const out = this.timecodeOutNow()
		const outRunning = !!(out && out.running)
		const src = this.status && this.status.timecode
		const outInfo = this.status && this.status.timecode_out
		this.setVariableValues({
			timecode: tc ? tc.text : '--:--:--:--',
			timecode_hms: tc ? tc.text.slice(0, 8) : '--:--:--',
			timecode_fps: tc ? tc.fps : '',
			timecode_state: tc ? (running ? 'läuft' : 'steht') : 'kein Signal',
			timecode_source: src ? src.source || '' : '',
			timecode_out: out ? out.text : '--:--:--:--',
			timecode_out_hms: out ? out.text.slice(0, 8) : '--:--:--',
			timecode_out_fps: out ? out.fps : '',
			timecode_out_state: out ? (outRunning ? 'läuft' : 'steht') : '',
			timecode_out_outputs: outInfo ? outInfo.source || 'aus' : '',
		})
		if (running !== this.tcRunning) {
			this.tcRunning = running
			this.checkFeedbacks('timecode_running', 'timecode_stopped')
		}
		if (outRunning !== this.tcOutRunning) {
			this.tcOutRunning = outRunning
			this.checkFeedbacks('timecode_out_running', 'timecode_out_stopped')
		}
	}

	cueById(id) {
		for (const c of this.cues.values()) if (c.id === id) return c
		const r = this.running.get(id)
		return r ? { id, number: r.number, name: r.name } : undefined
	}

	setCueStatus(id, status) {
		const c = this.cueById(id)
		if (c && this.cues.has(c.number)) this.cues.get(c.number).status = status
		const r = this.running.get(id)
		if (r) r.status = status
	}

	/** Aktueller Status eines Cues (per Nummer). */
	cueStatus(number) {
		const c = this.cues.get(String(number))
		if (!c) return undefined
		const r = this.running.get(c.id)
		return r && r.status ? r.status : c.status
	}

	/** Verstrichene Zeit eines laufenden Cues, lokal hochgerechnet. */
	elapsedOf(r) {
		let ms = r.elapsed_ms || 0
		if (!ms && this.localStart.has(r.id)) {
			// App meldet keine Laufzeit (z. B. Gruppe): selbst ab dem Start zählen.
			ms = Date.now() - this.localStart.get(r.id)
		} else if (r.status === 'Playing' && this.statusAt) ms += Date.now() - this.statusAt
		return r.duration_ms ? Math.min(ms, r.duration_ms) : ms
	}

	/** Restzeit in ms (null = unbekannte Dauer). */
	remainingOf(r) {
		if (!r.duration_ms) return null
		return Math.max(0, r.duration_ms - this.elapsedOf(r))
	}

	/** Der "aktuelle" Cue: zuletzt gestartet, sonst der erste laufende. */
	currentRunning() {
		if (this.lastStarted && this.running.has(this.lastStarted)) return this.running.get(this.lastStarted)
		const all = [...this.running.values()]
		return all.length ? all[all.length - 1] : undefined
	}

	tick() {
		if (!this.connected) return
		if (this.status && (this.status.timecode || this.status.timecode_out)) this.updateTimecodeVariables()
		if (this.running.size > 0) {
			this.updateRunningVariables()
			this.checkFeedbacks('remaining_below', 'cue_remaining_below')
		}
	}

	updateRunningVariables() {
		const running = [...this.running.values()]
		const cur = this.currentRunning()
		const values = {
			running_count: String(running.length),
			running_list: running.map((r) => r.number).join(', '),
			current_number: cur ? cur.number : '',
			current_name: cur ? cur.name : '',
			current_status: cur ? cur.status || '' : '',
			current_elapsed: cur ? fmtTime(this.elapsedOf(cur)) : '',
			current_remaining: cur ? fmtTime(this.remainingOf(cur)) : '',
			current_duration: cur ? (cur.duration_ms ? fmtTime(cur.duration_ms) : '--:--') : '',
			current_progress: cur && cur.duration_ms ? String(Math.round((this.elapsedOf(cur) / cur.duration_ms) * 100)) : '',
		}
		// Pro Cue: Status und Restzeit.
		for (const c of this.cues.values()) {
			const k = varKey(c.number)
			const r = this.running.get(c.id)
			values[`cue_${k}_status`] = this.cueStatus(c.number) || ''
			values[`cue_${k}_remaining`] = r ? fmtTime(this.remainingOf(r)) : c.duration_ms ? fmtTime(c.duration_ms) : '--:--'
			values[`cue_${k}_elapsed`] = r ? fmtTime(this.elapsedOf(r)) : '0:00'
		}
		this.setVariableValues(values)
	}

	/** Sendet ein RemoteCommand als JSON-Zeile an die App. */
	sendCommand(obj) {
		if (this.socket && this.socket.isConnected) {
			this.socket.send(JSON.stringify(obj) + '\n')
		} else {
			this.log('warn', `Nicht verbunden – Befehl verworfen: ${obj.action}`)
		}
	}

	/** Befehl, der eine Cue-ID braucht (Pause/Resume/Stop per Nummer). */
	sendForCue(action, number) {
		const c = this.cues.get(String(number).trim())
		if (!c) {
			this.log('warn', `Cue ${number} ist im aktiven Cart nicht bekannt`)
			return
		}
		this.sendCommand({ action, id: c.id })
	}

	// --------------------------------------------------------------- Definitionen

	updateDefinitions() {
		this.setActionDefinitions(this.getActionDefinitions())
		this.setFeedbackDefinitions(this.getFeedbackDefinitions())
		this.setVariableDefinitions(this.getVariableDefinitions())
		this.setPresetDefinitions(this.getPresetDefinitions())
	}

	getConfigFields() {
		return [
			{
				type: 'textinput',
				id: 'host',
				label: 'Ziel-Host (KuhPlay-Rechner)',
				width: 6,
				default: '127.0.0.1',
			},
			{
				type: 'number',
				id: 'port',
				label: 'TCP-Port',
				width: 3,
				min: 1,
				max: 65535,
				default: 9999,
			},
		]
	}

	/** Cue-Auswahl: Liste aus der Show, eigene Nummer erlaubt. */
	cueOption(label = 'Cue') {
		const choices = [...this.cues.values()].map((c) => ({ id: c.number, label: `${c.number}  ${c.name}`.trim() }))
		return {
			type: 'dropdown',
			id: 'cue',
			label,
			default: choices.length ? choices[0].id : '1',
			choices,
			allowCustom: true,
			tooltip: 'Cue-Nummer, z. B. 5.1 – Liste kommt aus der geöffneten Show',
		}
	}

	/** Route-Auswahl: alle oder eine bestimmte Output Route. */
	routeOption() {
		return {
			type: 'dropdown',
			id: 'route',
			label: 'Wo',
			default: '',
			choices: [{ id: '', label: 'Test-Grid über den Stages (wie in KuhPlay)' }, ...this.routes.map((r) => ({ id: r.name, label: r.name }))],
			allowCustom: true,
		}
	}

	/** Auswahl der HTML- und HTML-Data-Cues. */
	htmlCueOption() {
		const choices = [...this.cues.values()]
			.filter((c) => c.cue_type === 'Html' || c.cue_type === 'HtmlData')
			.map((c) => ({ id: c.number, label: `${c.number}  ${c.name} (${c.cue_type === 'Html' ? 'HTML' : 'Data'})` }))
		return {
			type: 'dropdown',
			id: 'cue',
			label: 'HTML- oder Data-Cue',
			default: choices.length ? choices[0].id : '1',
			choices,
			allowCustom: true,
			tooltip: 'HTML-Cue: Daten gehen direkt an ihn. Data-Cue: an dessen Ziel-HTML-Cue.',
		}
	}

	/** Text mit Companion-Variablen auflösen (ältere Companion: unverändert). */
	async parse(text, context) {
		const t = String(text ?? '')
		if (context && context.parseVariablesInString) return context.parseVariablesInString(t)
		if (this.parseVariablesInString) return this.parseVariablesInString(t)
		return t
	}

	/** Zahl/true/false/null als JSON-Wert, sonst Text. */
	static jsonValue(text) {
		const t = String(text).trim()
		if (t !== '' && !isNaN(Number(t))) return Number(t)
		if (t === 'true') return true
		if (t === 'false') return false
		if (t === 'null') return null
		return text
	}

	getActionDefinitions() {
		const simple = (name, action) => ({ name, options: [], callback: () => this.sendCommand({ action }) })
		return {
			go: simple('GO (nächster Cue)', 'go'),
			panic: simple('Panic (alles stoppen)', 'panic'),
			pause_all: simple('Pause All', 'pause_all'),
			resume_all: simple('Resume All', 'resume_all'),
			timecode_start: simple('Timecode-Generator: Start', 'timecode_start'),
			timecode_stop: simple('Timecode-Generator: Stop', 'timecode_stop'),
			timecode_reset: simple('Timecode-Generator: Reset (Startwert)', 'timecode_reset'),
			timecode_toggle: {
				name: 'Timecode-Generator: Start/Stop umschalten',
				options: [],
				callback: () => {
					const out = this.timecodeOutNow()
					this.sendCommand({ action: out && out.running ? 'timecode_stop' : 'timecode_start' })
				},
			},
			timecode_set: {
				name: 'Timecode-Generator: setzen',
				options: [
					{
						type: 'textinput',
						id: 'value',
						label: 'Wert (HH:MM:SS:FF, Drop-Frame HH:MM:SS;FF)',
						default: '01:00:00:00',
						useVariables: true,
					},
				],
				callback: async (a, context) => {
					const value = await context.parseVariablesInString(String(a.options.value))
					this.sendCommand({ action: 'timecode_set', value: value.trim() })
				},
			},
			toggle_pause_all: {
				name: 'Pause/Resume All umschalten',
				options: [],
				callback: () => {
					const anyPlaying = [...this.running.values()].some((r) => r.status === 'Playing')
					this.sendCommand({ action: anyPlaying ? 'pause_all' : 'resume_all' })
				},
			},
			reset: simple('Reset (alles stoppen + Playhead zurück)', 'reset'),
			go_to: {
				name: 'GO Cue … (springen und starten)',
				options: [this.cueOption()],
				callback: (a) => this.sendCommand({ action: 'go_to', cue: String(a.options.cue).trim() }),
			},
			stop_cue: {
				name: 'Cue stoppen',
				options: [this.cueOption()],
				callback: (a) => this.sendForCue('stop_cue', a.options.cue),
			},
			pause_cue: {
				name: 'Cue pausieren',
				options: [this.cueOption()],
				callback: (a) => this.sendForCue('pause_cue', a.options.cue),
			},
			resume_cue: {
				name: 'Cue fortsetzen',
				options: [this.cueOption()],
				callback: (a) => this.sendForCue('resume_cue', a.options.cue),
			},
			toggle_cue: {
				name: 'Cue umschalten (Start / Pause / Fortsetzen)',
				options: [this.cueOption()],
				callback: (a) => {
					const n = String(a.options.cue).trim()
					const st = this.cueStatus(n)
					if (st === 'Playing') this.sendForCue('pause_cue', n)
					else if (st === 'Paused') this.sendForCue('resume_cue', n)
					else this.sendCommand({ action: 'go_to', cue: n })
				},
			},
			start_stop_cue: {
				name: 'Cue Start/Stop umschalten',
				options: [this.cueOption()],
				callback: (a) => {
					const n = String(a.options.cue).trim()
					if (ACTIVE_STATES.has(this.cueStatus(n))) this.sendForCue('stop_cue', n)
					else this.sendCommand({ action: 'go_to', cue: n })
				},
			},
			arm: {
				name: 'Cue arm/disarm',
				options: [
					this.cueOption(),
					{ type: 'checkbox', id: 'armed', label: 'Armed', default: true },
				],
				callback: (a) =>
					this.sendCommand({ action: 'arm', cue: String(a.options.cue).trim(), armed: !!a.options.armed }),
			},
			toggle_arm: {
				name: 'Cue arm/disarm umschalten',
				options: [this.cueOption()],
				callback: (a) => {
					const n = String(a.options.cue).trim()
					const c = this.cues.get(n)
					this.sendCommand({ action: 'arm', cue: n, armed: c ? !c.armed : true })
				},
			},
			set_show_mode: {
				name: 'Show-Mode setzen',
				options: [{ type: 'checkbox', id: 'enabled', label: 'Show-Mode aktiv', default: true }],
				callback: (a) => this.sendCommand({ action: 'set_show_mode', enabled: !!a.options.enabled }),
			},
			toggle_show_mode: {
				name: 'Show-Mode umschalten',
				options: [],
				callback: () =>
					this.sendCommand({ action: 'set_show_mode', enabled: !(this.status && this.status.show_mode) }),
			},
			set_playhead: {
				name: 'Playhead auf Cue setzen (ohne Start)',
				options: [this.cueOption()],
				callback: (a) => this.sendForCue('set_playhead', a.options.cue),
			},
			test_pattern: {
				name: 'Testgrid an/aus',
				options: [
					this.routeOption(),
					{
						type: 'dropdown',
						id: 'mode',
						label: 'Schalten',
						default: 'toggle',
						choices: [
							{ id: 'toggle', label: 'Umschalten' },
							{ id: 'on', label: 'An' },
							{ id: 'off', label: 'Aus' },
						],
					},
				],
				callback: (a) => {
					const cmd = { action: 'set_test_pattern' }
					if (a.options.route) cmd.route = String(a.options.route)
					if (a.options.mode === 'on') cmd.enabled = true
					if (a.options.mode === 'off') cmd.enabled = false
					this.sendCommand(cmd)
				},
			},
			output_mode: {
				name: 'Playout Vollbild an/aus',
				options: [
					{
						type: 'dropdown',
						id: 'mode',
						label: 'Ausgabe',
						default: 'toggle',
						choices: [
							{ id: 'toggle', label: 'Vollbild umschalten (an ↔ aus)' },
							{ id: 'displays', label: 'Vollbild auf den Ausgängen' },
							{ id: 'preview', label: 'Nur Vorschau-Fenster' },
							{ id: 'off', label: 'Aus' },
						],
					},
				],
				callback: (a) => {
					let mode = a.options.mode
					if (mode === 'toggle') mode = this.status && this.status.output_mode === 'displays' ? 'off' : 'displays'
					this.sendCommand({ action: 'set_output_mode', mode })
				},
			},
			send_json: {
				name: 'HTML: JSON-Daten senden',
				description: 'Schickt ein JSON-Objekt an einen laufenden HTML-Cue (Companion-Variablen erlaubt).',
				options: [
					this.htmlCueOption(),
					{
						type: 'textinput',
						id: 'json',
						label: 'JSON',
						default: '{"title": "Hallo", "score": 0}',
						useVariables: true,
					},
				],
				callback: async (a, context) => {
					const text = await this.parse(a.options.json, context)
					let data
					try {
						data = JSON.parse(text)
					} catch (e) {
						this.log('error', `Ungültiges JSON: ${e.message} – ${text}`)
						return
					}
					this.sendCommand({ action: 'send_data', cue: String(a.options.cue).trim(), data })
				},
			},
			send_value: {
				name: 'HTML: einzelnen Wert senden (Feld = Wert)',
				description: 'Schickt {"Feld": Wert} an einen laufenden HTML-Cue, z. B. score = 3.',
				options: [
					this.htmlCueOption(),
					{ type: 'textinput', id: 'key', label: 'Feld', default: 'score', useVariables: true },
					{ type: 'textinput', id: 'value', label: 'Wert', default: '0', useVariables: true },
				],
				callback: async (a, context) => {
					const key = (await this.parse(a.options.key, context)).trim()
					if (!key) return
					const value = KuhPlayInstance.jsonValue(await this.parse(a.options.value, context))
					this.sendCommand({ action: 'send_data', cue: String(a.options.cue).trim(), data: { [key]: value } })
				},
			},
			push_data_cue: {
				name: 'HTML: Data-Cue senden (gespeicherte Daten)',
				description: 'Schickt die im Data-Cue hinterlegten JSON-Daten an sein Ziel, ohne den Cue zu starten.',
				options: [this.htmlCueOption()],
				callback: (a) => this.sendForCue('push_json', a.options.cue),
			},
			get_status: simple('Status anfordern', 'get_status'),
		}
	}

	getFeedbackDefinitions() {
		const cueFb = (name, description, test, style = { bgcolor: GREEN, color: BLACK }, extra = []) => ({
			type: 'boolean',
			name,
			description,
			options: [this.cueOption(), ...extra],
			defaultStyle: style,
			callback: (fb) => test(String(fb.options.cue).trim(), fb.options),
		})
		return {
			cue_running: cueFb('Cue läuft', 'Aktiv, solange der Cue läuft (inkl. Pre-/Post-Wait und Pause).', (n) =>
				[...this.running.values()].some((r) => r.number === n),
			),
			cue_playing: cueFb('Cue spielt (nicht pausiert)', 'Aktiv, solange der Cue tatsächlich abspielt.', (n) =>
				this.cueStatus(n) === 'Playing',
			),
			cue_paused: cueFb(
				'Cue pausiert',
				'Aktiv, solange der Cue pausiert ist.',
				(n) => this.cueStatus(n) === 'Paused',
				{ bgcolor: ORANGE, color: BLACK },
			),
			cue_state: cueFb(
				'Cue-Status ist …',
				'Aktiv, wenn der Cue den gewählten Status hat.',
				(n, o) => this.cueStatus(n) === o.state,
				{ bgcolor: GREEN, color: BLACK },
				[{ type: 'dropdown', id: 'state', label: 'Status', default: 'Playing', choices: CUE_STATES }],
			),
			cue_disarmed: cueFb(
				'Cue ist disarmed',
				'Aktiv, wenn der Cue disarmed ist (wird bei GO übersprungen).',
				(n) => {
					const c = this.cues.get(n)
					return !!c && !c.armed
				},
				{ bgcolor: rgb(80, 80, 80), color: rgb(180, 180, 180) },
			),
			cue_is_standby: cueFb(
				'Cue ist Standby (nächster GO)',
				'Aktiv, wenn dieser Cue beim nächsten GO startet.',
				(n) => !!(this.status && this.status.standby && this.status.standby.number === n),
				{ bgcolor: rgb(241, 196, 15), color: BLACK },
			),
			cue_remaining_below: cueFb(
				'Cue-Restzeit unter …',
				'Aktiv, wenn der laufende Cue weniger als die angegebene Zeit übrig hat.',
				(n, o) => {
					const r = [...this.running.values()].find((x) => x.number === n)
					const rem = r ? this.remainingOf(r) : null
					return rem !== null && rem <= (Number(o.seconds) || 0) * 1000
				},
				{ bgcolor: RED, color: WHITE },
				[{ type: 'number', id: 'seconds', label: 'Sekunden', default: 10, min: 0, max: 36000 }],
			),
			remaining_below: {
				type: 'boolean',
				name: 'Aktueller Cue: Restzeit unter …',
				description: 'Aktiv, wenn der zuletzt gestartete Cue weniger als die angegebene Zeit übrig hat.',
				options: [{ type: 'number', id: 'seconds', label: 'Sekunden', default: 10, min: 0, max: 36000 }],
				defaultStyle: { bgcolor: RED, color: WHITE },
				callback: (fb) => {
					const cur = this.currentRunning()
					const rem = cur ? this.remainingOf(cur) : null
					return rem !== null && rem <= (Number(fb.options.seconds) || 0) * 1000
				},
			},
			any_running: {
				type: 'boolean',
				name: 'Irgendein Cue läuft',
				description: 'Aktiv, solange mindestens ein Cue läuft.',
				options: [],
				defaultStyle: { bgcolor: GREEN, color: BLACK },
				callback: () => this.running.size > 0,
			},
			any_paused: {
				type: 'boolean',
				name: 'Irgendein Cue pausiert',
				description: 'Aktiv, solange mindestens ein Cue pausiert ist.',
				options: [],
				defaultStyle: { bgcolor: ORANGE, color: BLACK },
				callback: () => [...this.running.values()].some((r) => r.status === 'Paused'),
			},
			test_pattern: {
				type: 'boolean',
				name: 'Testgrid aktiv',
				description: 'Alle Ausgänge: Test-Grid über den Stages (wie der Button in KuhPlay). Sonst: Testbild dieses Ausgangs.',
				options: [this.routeOption()],
				defaultStyle: { bgcolor: rgb(41, 128, 185), color: WHITE },
				callback: (fb) =>
					fb.options.route
						? this.routes.some((r) => r.test_pattern && r.name === fb.options.route)
						: !!(this.status && this.status.test_grid),
			},
			cue_at_playhead: cueFb(
				'Playhead steht auf Cue',
				'Aktiv, wenn der Playhead (nächster GO) auf diesem Cue steht.',
				(n) => {
					const list = (this.status && this.status.cues) || []
					const ph = this.status ? list[this.status.playhead] : undefined
					return !!ph && ph.number === n
				},
				{ bgcolor: rgb(241, 196, 15), color: BLACK },
			),
			fullscreen: {
				type: 'boolean',
				name: 'Playout im Vollbild',
				description: 'Aktiv, solange die Video-Ausgabe im Vollbild auf den Ausgängen läuft.',
				options: [],
				defaultStyle: { bgcolor: rgb(41, 128, 185), color: WHITE },
				callback: () => !!(this.status && this.status.output_mode === 'displays'),
			},
			timecode_running: {
				type: 'boolean',
				name: 'Timecode läuft',
				description: 'Aktiv, solange externer Timecode (LTC/MTC/OSC) ankommt.',
				options: [],
				defaultStyle: { bgcolor: GREEN, color: BLACK },
				callback: () => {
					const tc = this.timecodeNow()
					return !!(tc && tc.running)
				},
			},
			timecode_stopped: {
				type: 'boolean',
				name: 'Timecode steht / fehlt',
				description: 'Aktiv, wenn kein Timecode (mehr) ankommt.',
				options: [],
				defaultStyle: { bgcolor: RED, color: WHITE },
				callback: () => {
					const tc = this.timecodeNow()
					return !(tc && tc.running)
				},
			},
			timecode_out_running: {
				type: 'boolean',
				name: 'Ausgehender Timecode läuft',
				description: 'Aktiv, solange der Timecode-Generator (LTC/MTC-Ausgang) läuft.',
				options: [],
				defaultStyle: { bgcolor: GREEN, color: BLACK },
				callback: () => {
					const out = this.timecodeOutNow()
					return !!(out && out.running)
				},
			},
			timecode_out_stopped: {
				type: 'boolean',
				name: 'Ausgehender Timecode steht',
				description: 'Aktiv, solange der Timecode-Generator steht.',
				options: [],
				defaultStyle: { bgcolor: RED, color: WHITE },
				callback: () => {
					const out = this.timecodeOutNow()
					return !(out && out.running)
				},
			},
			show_mode: {
				type: 'boolean',
				name: 'Show-Mode aktiv',
				description: 'Aktiv, solange KuhPlay im Show-Mode ist.',
				options: [],
				defaultStyle: { bgcolor: rgb(125, 60, 152), color: WHITE },
				callback: () => !!(this.status && this.status.show_mode),
			},
			connected: {
				type: 'boolean',
				name: 'Verbunden mit KuhPlay',
				description: 'Aktiv, solange die TCP-Verbindung steht.',
				options: [],
				defaultStyle: { bgcolor: GREEN, color: BLACK },
				callback: () => !!this.connected,
			},
			disconnected: {
				type: 'boolean',
				name: 'Keine Verbindung zu KuhPlay',
				description: 'Aktiv, solange keine Verbindung besteht – gut als Warnung auf dem GO-Button.',
				options: [],
				defaultStyle: { bgcolor: RED, color: WHITE },
				callback: () => !this.connected,
			},
		}
	}

	getVariableDefinitions() {
		const defs = [
			{ variableId: 'connected', name: 'Verbunden (yes/no)' },
			{ variableId: 'show_name', name: 'Show-Name' },
			{ variableId: 'show_mode', name: 'Show-Mode (An/Aus)' },
			{ variableId: 'active_cart', name: 'Aktiver Cart (Nummer)' },
			{ variableId: 'active_cart_name', name: 'Aktiver Cart (Name)' },
			{ variableId: 'cart_count', name: 'Anzahl Carts' },
			{ variableId: 'cart_names', name: 'Alle Carts (Namen)' },
			{ variableId: 'cue_count', name: 'Anzahl Cues im aktiven Cart' },
			{ variableId: 'playhead', name: 'Playhead (Index)' },
			{ variableId: 'standby_number', name: 'Standby-Cue (Nummer)' },
			{ variableId: 'standby_name', name: 'Standby-Cue (Name)' },
			{ variableId: 'standby_armed', name: 'Standby-Cue armed (yes/no)' },
			{ variableId: 'playhead_number', name: 'Playhead: Cue-Nummer' },
			{ variableId: 'playhead_name', name: 'Playhead: Cue-Name' },
			{ variableId: 'playhead_position', name: 'Playhead: Position (x/y)' },
			{ variableId: 'test_pattern', name: 'Testgrid über den Stages (An/Aus)' },
			{ variableId: 'test_pattern_routes', name: 'Testbild an auf (Output Routes)' },
			{ variableId: 'route_names', name: 'Ausgänge (Output Routes)' },
			{ variableId: 'output_mode', name: 'Video-Ausgabe (Aus/Vorschau/Vollbild)' },
			{ variableId: 'timecode', name: 'Timecode (HH:MM:SS:FF)' },
			{ variableId: 'timecode_hms', name: 'Timecode (HH:MM:SS)' },
			{ variableId: 'timecode_fps', name: 'Timecode Bildrate' },
			{ variableId: 'timecode_state', name: 'Timecode-Status (läuft/steht/kein Signal)' },
			{ variableId: 'timecode_source', name: 'Timecode-Quelle (LTC/MTC/OSC/GEN)' },
			{ variableId: 'timecode_out', name: 'Ausgehender Timecode (HH:MM:SS:FF)' },
			{ variableId: 'timecode_out_hms', name: 'Ausgehender Timecode (HH:MM:SS)' },
			{ variableId: 'timecode_out_fps', name: 'Ausgehender Timecode Bildrate' },
			{ variableId: 'timecode_out_state', name: 'Ausgehender Timecode-Status (läuft/steht)' },
			{ variableId: 'timecode_out_outputs', name: 'Timecode-Ausgänge (LTC+MTC/LTC/MTC/aus)' },
			{ variableId: 'next_number', name: 'Cue nach dem Standby (Nummer)' },
			{ variableId: 'next_name', name: 'Cue nach dem Standby (Name)' },
			{ variableId: 'running_count', name: 'Anzahl laufender Cues' },
			{ variableId: 'running_list', name: 'Laufende Cues (Nummern)' },
			{ variableId: 'current_number', name: 'Aktueller Cue (Nummer)' },
			{ variableId: 'current_name', name: 'Aktueller Cue (Name)' },
			{ variableId: 'current_status', name: 'Aktueller Cue (Status)' },
			{ variableId: 'current_elapsed', name: 'Aktueller Cue: verstrichen (m:ss)' },
			{ variableId: 'current_remaining', name: 'Aktueller Cue: Restzeit (m:ss)' },
			{ variableId: 'current_duration', name: 'Aktueller Cue: Dauer (m:ss)' },
			{ variableId: 'current_progress', name: 'Aktueller Cue: Fortschritt (%)' },
			{ variableId: 'last_event', name: 'Letztes Ereignis' },
			{ variableId: 'last_error', name: 'Letzter Fehler' },
		]
		for (const c of this.cues.values()) {
			const k = varKey(c.number)
			defs.push(
				{ variableId: `cue_${k}_status`, name: `Cue ${c.number} (${c.name}): Status` },
				{ variableId: `cue_${k}_elapsed`, name: `Cue ${c.number} (${c.name}): verstrichen` },
				{ variableId: `cue_${k}_remaining`, name: `Cue ${c.number} (${c.name}): Restzeit` },
			)
		}
		return defs
	}

	/** Fertige Buttons für die Presets-Liste in Companion. */
	getPresetDefinitions() {
		const v = (name) => `$(${this.label}:${name})`
		const button = (category, name, text, bgcolor, actionId, options = {}, feedbacks = []) => ({
			type: 'button',
			category,
			name,
			style: { text, size: 'auto', color: WHITE, bgcolor },
			steps: [{ down: [{ actionId, options }], up: [] }],
			feedbacks,
		})
		const warnOffline = { feedbackId: 'disconnected', options: {}, style: { bgcolor: RED, color: WHITE } }
		const presets = {
			go: button('Playback', 'GO', 'GO', rgb(0, 138, 46), 'go', {}, [warnOffline]),
			go_next: button(
				'Playback',
				'GO mit Standby-Anzeige',
				`GO\\n${v('standby_number')} ${v('standby_name')}`,
				rgb(0, 138, 46),
				'go',
				{},
				[warnOffline],
			),
			panic: button('Playback', 'Panic', 'PANIC', RED, 'panic'),
			toggle_pause_all: button('Playback', 'Pause/Resume All', 'PAUSE\\nRESUME', rgb(31, 97, 141), 'toggle_pause_all', {}, [
				{ feedbackId: 'any_paused', options: {}, style: { bgcolor: ORANGE, color: BLACK } },
			]),
			pause_all: button('Playback', 'Pause All', 'PAUSE\\nALL', ORANGE, 'pause_all'),
			resume_all: button('Playback', 'Resume All', 'RESUME\\nALL', rgb(31, 97, 141), 'resume_all'),
			reset: button('Playback', 'Reset', 'RESET', rgb(85, 85, 85), 'reset'),

			standby: button('Status', 'Standby-Cue (drücken = GO)', `NEXT\\n${v('standby_number')}\\n${v('standby_name')}`, BLACK, 'go'),
			current: button(
				'Status',
				'Aktueller Cue mit Restzeit',
				`${v('current_number')} ${v('current_name')}\\n-${v('current_remaining')}`,
				BLACK,
				'get_status',
				{},
				[
					{ feedbackId: 'any_running', options: {}, style: { bgcolor: rgb(20, 90, 50), color: WHITE } },
					{ feedbackId: 'remaining_below', options: { seconds: 10 }, style: { bgcolor: RED, color: WHITE } },
				],
			),
			countdown: button('Status', 'Countdown aktueller Cue', `-${v('current_remaining')}`, BLACK, 'get_status', {}, [
				{ feedbackId: 'remaining_below', options: { seconds: 10 }, style: { bgcolor: RED, color: WHITE } },
			]),
			running: button('Status', 'Laufende Cues', `LÄUFT\\n${v('running_count')}`, BLACK, 'get_status', {}, [
				{ feedbackId: 'any_running', options: {}, style: { bgcolor: GREEN, color: BLACK } },
			]),
			show_info: button('Status', 'Show und Cart', `${v('show_name')}\\n${v('active_cart_name')}`, BLACK, 'get_status'),
			connection: button('Status', 'Verbindung', 'KuhPlay\\nOFFLINE', RED, 'get_status', {}, [
				{ feedbackId: 'connected', options: {}, style: { bgcolor: rgb(20, 90, 50), color: WHITE, text: 'KuhPlay\\nOK' } },
			]),
			last_event: button('Status', 'Letztes Ereignis', `${v('last_event')}`, BLACK, 'get_status'),

			playhead: button('Status', 'Playhead (wo sind wir)', `PLAYHEAD\\n${v('playhead_number')} ${v('playhead_name')}\\n${v('playhead_position')}`, BLACK, 'get_status'),
			next_after: button('Status', 'Danach (Cue nach Standby)', `DANACH\\n${v('next_number')} ${v('next_name')}`, BLACK, 'get_status'),
			elapsed: button('Status', 'Laufzeit aktueller Cue', `${v('current_elapsed')}\\n/ ${v('current_duration')}`, BLACK, 'get_status', {}, [
				{ feedbackId: 'any_running', options: {}, style: { bgcolor: rgb(20, 90, 50), color: WHITE } },
			]),
			running_list: button('Status', 'Was läuft (Nummern)', `LÄUFT:\\n${v('running_list')}`, BLACK, 'get_status', {}, [
				{ feedbackId: 'any_running', options: {}, style: { bgcolor: rgb(20, 90, 50), color: WHITE } },
			]),
			last_error: button('Status', 'Letzter Fehler', `${v('last_error')}`, BLACK, 'get_status'),

			test_pattern_all: button('Testgrid', 'Testgrid alle umschalten', 'TEST\\nGRID', rgb(51, 51, 51), 'test_pattern', { route: '', mode: 'toggle' }, [
				{ feedbackId: 'test_pattern', options: { route: '' }, style: { bgcolor: rgb(41, 128, 185), color: WHITE } },
			]),
			test_pattern_on: button('Testgrid', 'Testgrid alle an', 'TESTGRID\\nAN', rgb(41, 128, 185), 'test_pattern', { route: '', mode: 'on' }),
			test_pattern_off: button('Testgrid', 'Testgrid alle aus', 'TESTGRID\\nAUS', rgb(51, 51, 51), 'test_pattern', { route: '', mode: 'off' }),

			fullscreen_toggle: button('Playout', 'Vollbild umschalten', 'VOLL\\nBILD', rgb(51, 51, 51), 'output_mode', { mode: 'toggle' }, [
				{ feedbackId: 'fullscreen', options: {}, style: { bgcolor: rgb(41, 128, 185), color: WHITE } },
			]),
			fullscreen_on: button('Playout', 'Vollbild an', 'VOLLBILD\\nAN', rgb(41, 128, 185), 'output_mode', { mode: 'displays' }),
			fullscreen_off: button('Playout', 'Vollbild aus', 'VOLLBILD\\nAUS', rgb(51, 51, 51), 'output_mode', { mode: 'off' }),
			preview: button('Playout', 'Nur Vorschau', 'VOR\\nSCHAU', rgb(51, 51, 51), 'output_mode', { mode: 'preview' }),
			output_state: button('Playout', 'Ausgabe-Status', `AUSGABE\\n${v('output_mode')}`, BLACK, 'get_status', {}, [
				{ feedbackId: 'fullscreen', options: {}, style: { bgcolor: rgb(41, 128, 185), color: WHITE } },
			]),

			timecode_clock: button('Timecode', 'Timecode-Uhr (Eingang)', `TC IN\\n${v('timecode')}`, BLACK, 'get_status', {}, [
				{ feedbackId: 'timecode_running', options: {}, style: { bgcolor: rgb(20, 90, 50), color: WHITE } },
			]),
			timecode_status: button('Timecode', 'Timecode-Status (Eingang)', `TC IN ${v('timecode_source')}\\n${v('timecode_state')}\\n${v('timecode_fps')}`, BLACK, 'get_status', {}, [
				{ feedbackId: 'timecode_running', options: {}, style: { bgcolor: GREEN, color: BLACK } },
				{ feedbackId: 'timecode_stopped', options: {}, style: { bgcolor: RED, color: WHITE } },
			]),
			timecode_out_clock: button('Timecode', 'Timecode-Uhr (Ausgang)', `TC OUT\\n${v('timecode_out')}`, BLACK, 'timecode_toggle', {}, [
				{ feedbackId: 'timecode_out_running', options: {}, style: { bgcolor: rgb(20, 90, 50), color: WHITE } },
			]),
			timecode_out_status: button('Timecode', 'Timecode-Status (Ausgang)', `TC OUT ${v('timecode_out_outputs')}\\n${v('timecode_out_state')}\\n${v('timecode_out_fps')}`, BLACK, 'timecode_toggle', {}, [
				{ feedbackId: 'timecode_out_running', options: {}, style: { bgcolor: GREEN, color: BLACK } },
				{ feedbackId: 'timecode_out_stopped', options: {}, style: { bgcolor: RED, color: WHITE } },
			]),
			timecode_out_start: button('Timecode', 'Generator Start', 'TC\\nSTART', rgb(0, 138, 46), 'timecode_start', {}, [
				{ feedbackId: 'timecode_out_running', options: {}, style: { bgcolor: GREEN, color: BLACK } },
			]),
			timecode_out_stop: button('Timecode', 'Generator Stop', 'TC\\nSTOP', rgb(51, 51, 51), 'timecode_stop'),
			timecode_out_reset: button('Timecode', 'Generator Reset', 'TC\\nRESET', rgb(51, 51, 51), 'timecode_reset'),

			show_mode_toggle: button('Show-Mode', 'Show-Mode umschalten', 'SHOW\\nMODE', rgb(51, 51, 51), 'toggle_show_mode', {}, [
				{ feedbackId: 'show_mode', options: {}, style: { bgcolor: rgb(125, 60, 152), color: WHITE } },
			]),
			show_mode_on: button('Show-Mode', 'Show-Mode an', 'SHOW\\nMODE AN', rgb(125, 60, 152), 'set_show_mode', { enabled: true }),
			show_mode_off: button('Show-Mode', 'Show-Mode aus', 'SHOW\\nMODE AUS', rgb(51, 51, 51), 'set_show_mode', { enabled: false }),
		}

		// Pro Cue der geöffneten Show (sonst 1–10): Start/Pause-Button mit
		// Status-Farben und Restzeit, dazu Stop und Arm.
		const known = [...this.cues.values()]
		const cueList = known.length ? known : Array.from({ length: 10 }, (_, i) => ({ number: String(i + 1), name: '' }))
		for (const c of cueList) {
			const n = c.number
			const k = varKey(n)
			const title = c.name ? `${n}\\n${c.name}` : `CUE\\n${n}`
			const timeLine = known.length ? `\\n${v(`cue_${k}_remaining`)}` : ''
			presets[`cue_${k}`] = button('Cues: Start/Pause', `Cue ${n} ${c.name}`.trim(), title + timeLine, rgb(34, 34, 34), 'toggle_cue', { cue: n }, [
				{ feedbackId: 'cue_disarmed', options: { cue: n }, style: { bgcolor: rgb(60, 60, 60), color: rgb(150, 150, 150) } },
				{ feedbackId: 'cue_is_standby', options: { cue: n }, style: { bgcolor: rgb(120, 100, 0), color: WHITE } },
				{ feedbackId: 'cue_playing', options: { cue: n }, style: { bgcolor: GREEN, color: BLACK } },
				{ feedbackId: 'cue_paused', options: { cue: n }, style: { bgcolor: ORANGE, color: BLACK } },
				{ feedbackId: 'cue_remaining_below', options: { cue: n, seconds: 10 }, style: { bgcolor: RED, color: WHITE } },
			])
			presets[`stop_${k}`] = button('Cues: Stop', `Cue ${n} stoppen`, `STOP\\n${n}`, rgb(80, 20, 20), 'stop_cue', { cue: n }, [
				{ feedbackId: 'cue_running', options: { cue: n }, style: { bgcolor: RED, color: WHITE } },
			])
			presets[`playhead_${k}`] = button('Cues: Playhead setzen', `Playhead auf ${n}`, `PH →\\n${n}`, rgb(60, 50, 0), 'set_playhead', { cue: n }, [
				{ feedbackId: 'cue_at_playhead', options: { cue: n }, style: { bgcolor: rgb(241, 196, 15), color: BLACK } },
			])
			presets[`arm_${k}`] = button('Cues: Arm', `Cue ${n} arm/disarm`, `ARM\\n${n}`, rgb(30, 60, 30), 'toggle_arm', { cue: n }, [
				{ feedbackId: 'cue_disarmed', options: { cue: n }, style: { bgcolor: rgb(60, 60, 60), color: rgb(150, 150, 150), text: `DISARMED\\n${n}` } },
			])
		}
		for (const c of known.filter((x) => x.cue_type === 'HtmlData')) {
			const k = varKey(c.number)
			presets[`data_${k}`] = button('HTML-Daten', `Data-Cue ${c.number} senden`, `DATA\\n${c.number}\\n${c.name}`, rgb(40, 40, 90), 'push_data_cue', { cue: c.number })
		}
		for (const c of known.filter((x) => x.cue_type === 'Html')) {
			const k = varKey(c.number)
			presets[`html_value_${k}`] = button('HTML-Daten', `Wert an ${c.number} senden`, `${c.name}\\nWERT`, rgb(40, 40, 90), 'send_value', { cue: c.number, key: 'score', value: '0' }, [
				{ feedbackId: 'cue_running', options: { cue: c.number }, style: { bgcolor: rgb(60, 60, 140), color: WHITE } },
			])
		}
		for (const r of this.routes) {
			const k = varKey(r.name)
			presets[`test_pattern_${k}`] = button('Testgrid', `Testgrid ${r.name}`, `GRID\\n${r.name}`, rgb(51, 51, 51), 'test_pattern', { route: r.name, mode: 'toggle' }, [
				{ feedbackId: 'test_pattern', options: { route: r.name }, style: { bgcolor: rgb(41, 128, 185), color: WHITE } },
			])
		}
		return presets
	}
}

runEntrypoint(KuhPlayInstance, [])
