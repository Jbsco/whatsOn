// Channel page JavaScript

async function loadChannelSchedule(channelId) {
    const list = document.getElementById('schedule-list');
    if (!list) return;

    try {
        const response = await fetch(`/api/channels/${channelId}/schedule`);
        const data = await response.json();

        renderChannelSchedule(list, data.blocks);
    } catch (error) {
        list.innerHTML = '<div class="error">Failed to load schedule</div>';
    }
}

function renderChannelSchedule(container, blocks) {
    if (!blocks || blocks.length === 0) {
        container.innerHTML = '<div class="no-data">No upcoming programs</div>';
        return;
    }

    container.innerHTML = '';

    blocks.slice(0, 5).forEach(block => {
        const item = document.createElement('div');
        item.className = 'schedule-item';

        const startTime = new Date(block.start_time);

        item.innerHTML = `
            <span class="schedule-time">${formatTime(startTime)}</span>
            <span class="schedule-title">${block.media_title}</span>
            <span class="schedule-duration">${block.media_duration} min</span>
        `;

        container.appendChild(item);
    });
}

// Fetch and display current program info on test card
async function updateTestCard(channelId) {
    const programEl = document.getElementById('test-card-program');
    const titleEl = document.getElementById('current-title');
    const timeEl = document.getElementById('test-card-time');
    if (!programEl) return;

    try {
        const response = await fetch(`/api/channels/${channelId}/current`);
        const data = await response.json();

        if (data.media && data.media.title) {
            programEl.textContent = data.media.title;
            if (titleEl) titleEl.textContent = data.media.title;
        } else {
            programEl.textContent = 'No program data';
        }
    } catch (error) {
        programEl.textContent = 'No program data';
    }

    if (timeEl) {
        timeEl.textContent = new Date().toLocaleTimeString([], {
            hour: '2-digit', minute: '2-digit', second: '2-digit'
        });
    }
}

function formatTime(date) {
    return date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}

// Start video playback — called from tune-in click (user interaction context)
function startPlayback(video, channelId) {
    video.src = `/api/stream/${channelId}`;
    video.play();

    // When the stream ends (episode finishes), reload to pick up next block
    video.addEventListener('ended', () => {
        setTimeout(() => { video.src = `/api/stream/${channelId}`; }, 2000);
    });

    // On error (stream died), try reloading
    let retryCount = 0;
    video.addEventListener('error', () => {
        retryCount++;
        if (retryCount > 5) return;
        setTimeout(() => { video.src = `/api/stream/${channelId}`; }, 3000);
    });
}

// Set up video player with tune-in overlay
async function initVideoPlayer(channelId) {
    const video = document.getElementById('channel-player');
    const overlay = document.getElementById('tune-in-overlay');
    const btn = document.getElementById('tune-in-btn');
    if (!video) return;

    // Fetch current program title
    try {
        const response = await fetch(`/api/channels/${channelId}/current`);
        const data = await response.json();

        if (data.media) {
            const titleEl = document.getElementById('current-title');
            if (titleEl) titleEl.textContent = data.media.title;
        }
    } catch (error) {
        console.error('Failed to fetch current media:', error);
    }

    // Tune-in click starts playback with full audio (user interaction grants permission)
    if (btn) {
        btn.addEventListener('click', () => {
            if (overlay) overlay.style.display = 'none';
            startPlayback(video, channelId);
        });
    }
}

// Load channel info and subscribe to updates
document.addEventListener('DOMContentLoaded', () => {
    const channelId = window.location.pathname.split('/').pop();
    if (channelId) {
        loadChannelSchedule(channelId);

        // Subscribe to this channel's updates via WebSocket
        setTimeout(() => {
            if (typeof subscribeToChannel === 'function') {
                subscribeToChannel(channelId);
            }
        }, 500);

        if (typeof IS_DEMO !== 'undefined' && IS_DEMO) {
            // Demo mode: show test card with current program info
            updateTestCard(channelId);
            setInterval(() => updateTestCard(channelId), 15000);
        } else {
            // Live mode: set up video player with offset seek
            initVideoPlayer(channelId);
        }
    }
});
