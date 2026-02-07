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

// WebSocket connection
let ws = null;

function connectWebSocket() {
    const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
    const wsUrl = `${protocol}//${window.location.host}/ws`;
    
    ws = new WebSocket(wsUrl);
    
    ws.onopen = () => {
        console.log('WebSocket connected');
    };
    
    ws.onmessage = (event) => {
        const data = JSON.parse(event.data);
        handleWebSocketMessage(data);
    };
    
    ws.onclose = () => {
        console.log('WebSocket disconnected, retrying in 5s...');
        setTimeout(connectWebSocket, 5000);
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
    if (titleEl) {
        titleEl.textContent = data.media_title;
    }
}

function updateSchedule(data) {
    // Update schedule display
    console.log('Schedule update:', data);
}

// Send WebSocket message
function sendWS(message) {
    if (ws && ws.readyState === WebSocket.OPEN) {
        ws.send(message);
    }
}

// Initialize on page load
document.addEventListener('DOMContentLoaded', () => {
    // Update time every second
    updateTime();
    setInterval(updateTime, 1000);
    
    // Connect WebSocket
    connectWebSocket();
});
