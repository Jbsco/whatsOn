// TV Guide page JavaScript

let currentOffset = 0;

function changeHours(hours) {
    currentOffset += hours;
    loadSchedule();
}

async function loadSchedule() {
    const grid = document.getElementById('guide-grid');
    if (!grid) return;
    
    const rows = grid.querySelectorAll('.guide-row');
    
    for (const row of rows) {
        const channelId = row.dataset.channel;
        const scheduleContainer = document.getElementById(`schedule-${channelId}`);
        
        if (scheduleContainer) {
            scheduleContainer.innerHTML = '<div class="loading">Loading...</div>';
            
            try {
                const response = await fetch(`/api/channels/${channelId}/schedule`);
                const data = await response.json();
                
                renderSchedule(scheduleContainer, data.blocks);
            } catch (error) {
                scheduleContainer.innerHTML = '<div class="error">Failed to load</div>';
            }
        }
    }
}

function renderSchedule(container, blocks) {
    if (!blocks || blocks.length === 0) {
        container.innerHTML = '<div class="no-data">No schedule</div>';
        return;
    }
    
    container.innerHTML = '';
    
    blocks.forEach(block => {
        const blockEl = document.createElement('div');
        blockEl.className = 'schedule-block';
        
        const startTime = new Date(block.start_time);
        const isCurrent = isCurrentlyPlaying(startTime, new Date(block.end_time));
        
        if (isCurrent) {
            blockEl.classList.add('current');
        }
        
        blockEl.innerHTML = `
            <div class="block-time">${formatTime(startTime)}</div>
            <div class="block-title">${block.media_title}</div>
        `;
        
        container.appendChild(blockEl);
    });
}

function isCurrentlyPlaying(start, end) {
    const now = new Date();
    return now >= start && now <= end;
}

function formatTime(date) {
    return date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}

// Load schedule on page load
document.addEventListener('DOMContentLoaded', () => {
    loadSchedule();
    
    // Refresh every 60 seconds
    setInterval(loadSchedule, 60000);
});
