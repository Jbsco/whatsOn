// Main JavaScript for whatsOn web interface

// Update current time display
function updateTime() {
    const timeElements = document.querySelectorAll('.current-time, #system-time');
    const now = new Date();
    const timeString = now.toLocaleTimeString();

    timeElements.forEach(el => {
        if (el) el.textContent = timeString;
    });
}

// WebSocket connection with exponential backoff
let ws = null;
let wsBackoff = 1000;
const WS_BACKOFF_MAX = 30000;

function connectWebSocket() {
    const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
    const wsUrl = `${protocol}//${window.location.host}/ws`;

    ws = new WebSocket(wsUrl);

    ws.onopen = () => {
        console.log('WebSocket connected');
        wsBackoff = 1000; // Reset backoff on successful connect
    };

    ws.onmessage = (event) => {
        const data = JSON.parse(event.data);
        handleWebSocketMessage(data);
    };

    ws.onclose = () => {
        console.log('WebSocket disconnected, retrying in ' + (wsBackoff / 1000) + 's...');
        setTimeout(connectWebSocket, wsBackoff);
        wsBackoff = Math.min(wsBackoff * 2, WS_BACKOFF_MAX);
    };

    ws.onerror = (error) => {
        console.error('WebSocket error:', error);
    };
}

function handleWebSocketMessage(data) {
    switch (data.type) {
        case 'time_update':
            // Time update handled by local interval
            break;
        case 'channel_update':
            updateChannelInfo(data);
            break;
        case 'schedule_update':
            updateSchedule(data);
            break;
        case 'error':
            console.error('Server error:', data.message);
            break;
    }
}

function updateChannelInfo(data) {
    const titleEl = document.getElementById('current-title');
    if (titleEl && data.media_title) {
        titleEl.textContent = data.media_title;
    }

    // Block transition — reload video source for the new media
    if (data.position === 0 && data.channel_id) {
        // Channel page video
        const channelPlayer = document.getElementById('channel-player');
        if (channelPlayer) {
            channelPlayer.src = '/api/stream/' + data.channel_id;
        }

        // Guide PIP video
        const pipVideo = document.getElementById('pip-video');
        if (pipVideo && pipVideo.style.display !== 'none' && pipVideo.src) {
            pipVideo.src = '/api/stream/' + data.channel_id;
        }
    }
}

function updateSchedule(data) {
    console.log('Schedule update:', data);
}

// Send WebSocket message
function sendWS(message) {
    if (ws && ws.readyState === WebSocket.OPEN) {
        ws.send(message);
    }
}

// Subscribe to a specific channel's updates
function subscribeToChannel(channelId) {
    sendWS('subscribe:' + channelId);
}

// Initialize on page load
document.addEventListener('DOMContentLoaded', () => {
    // Update time every second
    updateTime();
    setInterval(updateTime, 1000);

    // Connect WebSocket
    connectWebSocket();
});
