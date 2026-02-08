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

        // In demo mode, update test card with current program info
        if (typeof IS_DEMO !== 'undefined' && IS_DEMO) {
            updateTestCard(channelId);
            setInterval(() => updateTestCard(channelId), 15000);
        }
    }
});
