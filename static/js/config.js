// Config page JavaScript

async function loadConfig() {
    try {
        const response = await fetch('/api/channels');
        const data = await response.json();
        
        renderChannelList(data.channels);
    } catch (error) {
        console.error('Failed to load config:', error);
    }
}

function renderChannelList(channels) {
    const list = document.getElementById('channel-list');
    if (!list) return;
    
    list.innerHTML = '';
    
    channels.forEach(channel => {
        const item = document.createElement('div');
        item.className = 'config-item';
        item.innerHTML = `
            <span>${channel.name}</span>
            <button class="btn btn-small" onclick="editChannel('${channel.id}')">Edit</button>
        `;
        list.appendChild(item);
    });
}

function addChannel() {
    alert('Add channel functionality coming soon!');
}

function editChannel(channelId) {
    alert(`Edit channel: ${channelId}`);
}

function addSource() {
    alert('Add source functionality coming soon!');
}

async function reindexMedia() {
    if (!confirm('Reindex all media? This may take a while.')) {
        return;
    }
    
    try {
        const response = await fetch('/api/reindex', { method: 'POST' });
        if (response.ok) {
            alert('Media reindexing started!');
        } else {
            alert('Failed to start reindexing');
        }
    } catch (error) {
        alert('Error: ' + error.message);
    }
}

function exportConfig() {
    alert('Export functionality coming soon!');
}

function importConfig() {
    alert('Import functionality coming soon!');
}

// Form submission
document.addEventListener('DOMContentLoaded', () => {
    loadConfig();
    
    const form = document.getElementById('app-settings');
    if (form) {
        form.addEventListener('submit', (e) => {
            e.preventDefault();
            alert('Settings saved!');
        });
    }
});
