// Player page JavaScript

let currentChannel = null;
let player = null;

async function loadChannels() {
    const select = document.getElementById('channel-select');
    if (!select) return;
    
    try {
        const response = await fetch('/api/channels');
        const data = await response.json();
        
        data.channels.forEach(channel => {
            const option = document.createElement('option');
            option.value = channel.id;
            option.textContent = channel.name;
            select.appendChild(option);
        });
    } catch (error) {
        console.error('Failed to load channels:', error);
    }
}

function selectChannel(channelId) {
    if (!channelId) return;
    
    currentChannel = channelId;
    player = document.getElementById('main-player');
    
    // Load channel stream
    player.src = `/api/stream/${channelId}`;
    player.play();
    
    updateProgramInfo(channelId);
    
    // Subscribe to channel updates via WebSocket
    if (typeof sendWS === 'function') {
        sendWS(`subscribe:${channelId}`);
    }
}

async function updateProgramInfo(channelId) {
    const info = document.getElementById('program-info');
    if (!info) return;
    
    try {
        const response = await fetch(`/api/channels/${channelId}/current`);
        const data = await response.json();
        
        if (data.media) {
            info.innerHTML = `
                <h4>${data.media.title}</h4>
                <p>Duration: ${Math.floor(data.media.duration / 60)} minutes</p>
            `;
        } else {
            info.innerHTML = '<p>No media currently playing</p>';
        }
        
        updateStatus('Playing');
    } catch (error) {
        info.innerHTML = '<p>Failed to load program info</p>';
    }
}

function updateStatus(status) {
    const statusEl = document.getElementById('system-status');
    if (statusEl) {
        statusEl.textContent = status;
    }
}

// Event listeners
document.addEventListener('DOMContentLoaded', () => {
    loadChannels();
    
    const select = document.getElementById('channel-select');
    if (select) {
        select.addEventListener('change', (e) => {
            selectChannel(e.target.value);
        });
    }
    
    const btnPlay = document.getElementById('btn-play');
    const btnPause = document.getElementById('btn-pause');
    const btnStop = document.getElementById('btn-stop');
    
    if (btnPlay) {
        btnPlay.addEventListener('click', () => {
            if (player) {
                player.play();
                updateStatus('Playing');
            }
        });
    }
    
    if (btnPause) {
        btnPause.addEventListener('click', () => {
            if (player) {
                player.pause();
                updateStatus('Paused');
            }
        });
    }
    
    if (btnStop) {
        btnStop.addEventListener('click', () => {
            if (player) {
                player.pause();
                player.src = '';
                updateStatus('Stopped');
            }
        });
    }
});
