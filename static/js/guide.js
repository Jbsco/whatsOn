// TV Guide page JavaScript

// Timeline scale: 4, 8, or 24 hours
let timelineScale = 4;
const SCALES = [4, 8, 24];

// Cached schedule data per channel
let scheduleCache = {};

// Selected channel
let selectedChannelId = null;

// ── Initialization ──────────────────────────────────────────

document.addEventListener('DOMContentLoaded', () => {
    updateClock();
    renderTimeHeader();
    loadAllSchedules();

    // Update clock every second
    setInterval(updateClock, 1000);

    // Refresh schedules every 60 seconds
    setInterval(loadAllSchedules, 60000);

    // Update time indicator every 30 seconds
    setInterval(updateTimeIndicators, 30000);

    // Channel selection via data attributes (avoids inline JS escaping issues)
    document.querySelectorAll('.channel-info').forEach(el => {
        el.addEventListener('click', () => {
            selectChannel(el.dataset.channelId, el.dataset.channelName);
        });
    });
});

// Hotkey: T toggles timeline scale
document.addEventListener('keydown', (e) => {
    if (e.target.tagName === 'INPUT' || e.target.tagName === 'TEXTAREA') return;
    if (e.key === 't' || e.key === 'T') {
        cycleTimelineScale();
    }
});

// Scale indicator click also toggles
document.addEventListener('DOMContentLoaded', () => {
    const indicator = document.getElementById('scale-indicator');
    if (indicator) {
        indicator.addEventListener('click', cycleTimelineScale);
    }
});

// ── Timeline Scale ──────────────────────────────────────────

function cycleTimelineScale() {
    const idx = SCALES.indexOf(timelineScale);
    timelineScale = SCALES[(idx + 1) % SCALES.length];

    const indicator = document.getElementById('scale-indicator');
    if (indicator) indicator.textContent = timelineScale + 'h';

    renderTimeHeader();
    rerenderAllSchedules();
}

function getTimelineWindow() {
    const now = new Date();
    // Anchor to the start of the current hour
    const start = new Date(now);
    start.setMinutes(0, 0, 0);

    const end = new Date(start.getTime() + timelineScale * 60 * 60 * 1000);
    return { start, end, durationMs: end - start };
}

// ── Time Header ─────────────────────────────────────────────

function renderTimeHeader() {
    const header = document.getElementById('time-header');
    if (!header) return;

    const { start, end } = getTimelineWindow();
    header.innerHTML = '';

    // Determine interval based on scale
    let intervalMinutes;
    if (timelineScale <= 4) intervalMinutes = 30;
    else if (timelineScale <= 8) intervalMinutes = 60;
    else intervalMinutes = 120;

    const intervalMs = intervalMinutes * 60 * 1000;
    let t = new Date(start);

    while (t < end) {
        const col = document.createElement('div');
        col.className = 'time-col';
        col.textContent = formatTime(t);
        header.appendChild(col);
        t = new Date(t.getTime() + intervalMs);
    }
}

// ── Schedule Loading ────────────────────────────────────────

async function loadAllSchedules() {
    const grid = document.getElementById('guide-grid');
    if (!grid) return;

    const rows = grid.querySelectorAll('.guide-row');

    for (const row of rows) {
        const channelId = row.dataset.channel;
        const container = document.getElementById('schedule-' + channelId);
        if (!container) continue;

        try {
            const response = await fetch('/api/channels/' + channelId + '/schedule');
            const data = await response.json();
            scheduleCache[channelId] = data.blocks || [];
            renderSchedule(container, scheduleCache[channelId]);
        } catch (error) {
            container.innerHTML = '<div class="loading">Failed to load</div>';
        }
    }
}

function rerenderAllSchedules() {
    const grid = document.getElementById('guide-grid');
    if (!grid) return;

    const rows = grid.querySelectorAll('.guide-row');
    for (const row of rows) {
        const channelId = row.dataset.channel;
        const container = document.getElementById('schedule-' + channelId);
        if (!container || !scheduleCache[channelId]) continue;
        renderSchedule(container, scheduleCache[channelId]);
    }
}

// ── Schedule Rendering (Proportional) ───────────────────────

function renderSchedule(container, blocks) {
    if (!blocks || blocks.length === 0) {
        container.innerHTML = '<div class="loading">No schedule</div>';
        return;
    }

    const { start, end, durationMs } = getTimelineWindow();
    const windowStart = start.getTime();
    const windowEnd = end.getTime();

    container.innerHTML = '';

    // Filter and clip blocks to visible window
    for (const block of blocks) {
        const blockStart = new Date(block.start_time).getTime();
        const blockEnd = new Date(block.end_time).getTime();

        // Skip blocks entirely outside window
        if (blockEnd <= windowStart || blockStart >= windowEnd) continue;

        // Clip to window boundaries
        const visibleStart = Math.max(blockStart, windowStart);
        const visibleEnd = Math.min(blockEnd, windowEnd);
        const visibleDuration = visibleEnd - visibleStart;

        const widthPercent = (visibleDuration / durationMs) * 100;

        // Skip blocks too narrow to display
        if (widthPercent < 0.5) continue;

        const blockEl = document.createElement('div');
        blockEl.className = 'schedule-block';
        blockEl.style.width = widthPercent + '%';

        const now = Date.now();
        if (now >= blockStart && now < blockEnd) {
            blockEl.classList.add('current');
        }

        // Set tooltip for full title
        blockEl.title = block.media_title + ' (' + formatTime(new Date(block.start_time)) + ' - ' + formatTime(new Date(block.end_time)) + ')';

        const timeEl = document.createElement('span');
        timeEl.className = 'block-time';
        timeEl.textContent = formatTime(new Date(visibleStart === windowStart && blockStart < windowStart ? blockStart : visibleStart));

        const titleEl = document.createElement('span');
        titleEl.className = 'block-title';
        titleEl.textContent = block.media_title;

        blockEl.appendChild(timeEl);
        blockEl.appendChild(titleEl);

        container.appendChild(blockEl);
    }

    // If nothing visible, show placeholder
    if (container.children.length === 0) {
        container.innerHTML = '<div class="loading">No programs in this window</div>';
    }

    updateTimeIndicators();
}

// ── Time Indicator ──────────────────────────────────────────

function updateTimeIndicators() {
    // Remove existing indicators
    document.querySelectorAll('.time-indicator').forEach(el => el.remove());

    const { start, durationMs } = getTimelineWindow();
    const now = Date.now();
    const windowStart = start.getTime();
    const windowEnd = windowStart + durationMs;

    if (now < windowStart || now > windowEnd) return;

    const posPercent = ((now - windowStart) / durationMs) * 100;

    // Add indicator to each schedule-blocks container
    document.querySelectorAll('.schedule-blocks').forEach(container => {
        const indicator = document.createElement('div');
        indicator.className = 'time-indicator';
        indicator.style.left = posPercent + '%';
        container.appendChild(indicator);
    });
}

// ── Clock & Status Panel ────────────────────────────────────

function updateClock() {
    const now = new Date();

    const timeEl = document.getElementById('status-time');
    if (timeEl) {
        timeEl.textContent = now.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });
    }

    const dateEl = document.getElementById('status-date');
    if (dateEl) {
        dateEl.textContent = now.toLocaleDateString([], { weekday: 'long', year: 'numeric', month: 'long', day: 'numeric' });
    }
}

// ── Channel Selection ───────────────────────────────────────

function selectChannel(channelId, channelName) {
    selectedChannelId = channelId;

    // Update PIP channel indicator
    const pipChannel = document.getElementById('pip-channel');
    if (pipChannel) pipChannel.textContent = channelName || channelId;

    // Update channel info in status panel
    const chNameEl = document.getElementById('current-channel-name');
    if (chNameEl) chNameEl.textContent = channelName || channelId;

    // Update current show from cached schedule
    const blocks = scheduleCache[channelId];
    if (blocks && blocks.length > 0) {
        const now = Date.now();
        const currentBlock = blocks.find(b => {
            const s = new Date(b.start_time).getTime();
            const e = new Date(b.end_time).getTime();
            return now >= s && now < e;
        });

        const showEl = document.getElementById('current-show-name');
        if (showEl) {
            showEl.textContent = currentBlock ? currentBlock.media_title : 'No current program';
        }

        if (currentBlock) {
            const s = new Date(currentBlock.start_time).getTime();
            const e = new Date(currentBlock.end_time).getTime();
            const progress = ((now - s) / (e - s)) * 100;
            const progressFill = document.querySelector('#show-progress .progress-fill');
            if (progressFill) progressFill.style.width = Math.min(progress, 100) + '%';

            const elapsed = Math.floor((now - s) / 60000);
            const total = Math.floor((e - s) / 60000);
            const timeEl = document.getElementById('show-time');
            if (timeEl) timeEl.textContent = elapsed + 'm / ' + total + 'm';
        }
    }

    // Highlight selected row
    document.querySelectorAll('.guide-row').forEach(row => {
        row.style.outline = row.dataset.channel === channelId ? '1px solid var(--accent)' : '';
    });

    // Subscribe to this channel's WebSocket updates
    if (typeof subscribeToChannel === 'function') {
        subscribeToChannel(channelId);
    }

    // Show PIP preview
    if (typeof IS_DEMO !== 'undefined' && IS_DEMO) {
        showPipTestCard(channelId, channelName);
    } else {
        showPipVideo(channelId);
    }
}

// ── PIP Video (Live Mode) ───────────────────────────────────

async function showPipVideo(channelId) {
    const video = document.getElementById('pip-video');
    const placeholder = document.getElementById('pip-placeholder');
    if (!video) return;

    // Hide placeholder, show video
    if (placeholder) placeholder.style.display = 'none';
    video.style.display = '';

    // Switch to new channel stream
    // pause → set src → load (resets pipeline with new source) → play on ready
    video.pause();
    video.src = `/api/stream/${channelId}`;
    video.load();
    video.oncanplay = () => {
        video.oncanplay = null;
        video.play().catch(() => {});
    };

    // Fetch current show info
    try {
        const response = await fetch(`/api/channels/${channelId}/current`);
        const data = await response.json();

        const showEl = document.getElementById('current-show-name');
        if (showEl && data.media) {
            showEl.textContent = data.media.title;
        }
    } catch (error) {
        console.error('Failed to load PIP info:', error);
    }
}

// ── PIP Test Card (Demo Mode) ───────────────────────────────

async function showPipTestCard(channelId, channelName) {
    const testCard = document.getElementById('pip-test-card');
    const placeholder = document.getElementById('pip-placeholder');
    if (!testCard) return;

    // Show test card, hide placeholder
    testCard.style.display = '';
    if (placeholder) placeholder.style.display = 'none';

    const channelEl = document.getElementById('pip-tc-channel');
    if (channelEl) channelEl.textContent = channelName || channelId;

    const timeEl = document.getElementById('pip-tc-time');
    if (timeEl) {
        timeEl.textContent = new Date().toLocaleTimeString([], {
            hour: '2-digit', minute: '2-digit'
        });
    }

    // Fetch current program
    const programEl = document.getElementById('pip-tc-program');
    if (programEl) {
        try {
            const response = await fetch('/api/channels/' + channelId + '/current');
            const data = await response.json();
            programEl.textContent = (data.media && data.media.title)
                ? data.media.title : 'No program data';
        } catch (error) {
            programEl.textContent = 'No program data';
        }
    }
}

// ── PIP Controls ────────────────────────────────────────────

function togglePipMute() {
    const video = document.getElementById('pip-video');
    if (video) video.muted = !video.muted;
}

function openFullPlayer() {
    if (selectedChannelId) {
        window.location.href = '/channel/' + selectedChannelId;
    } else {
        window.location.href = '/player';
    }
}

// ── Utility ─────────────────────────────────────────────────

function formatTime(date) {
    return date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}
