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

function formatTime(date) {
    return date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}

// Load channel info
document.addEventListener('DOMContentLoaded', () => {
    const channelId = window.location.pathname.split('/').pop();
    if (channelId) {
        loadChannelSchedule(channelId);
    }
});
