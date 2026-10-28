# 1. Library Empty View (Welcome Screen)
welcome-screen.png

## Purpose
This screen serves as an entry point for users who have not yet added or imported any photos.

## Key Elements

### Welcome Message
A clear title that introduces the application and explains its purpose.  
Example: **"Welcome to Photos."**

### Instructions
Provide simple instructions to guide users on how to start adding photos. These may include:

- Connect a camera or memory card  
- Drag pictures directly into the app  
- Choose **Import** from the File menu  
- Turn on iCloud Photos in settings  

### Iconography / Visual Cues
Relevant icons for each of the actions above (camera, drag and drop, import, cloud).

### Buttons for Next Steps
Actionable items such as:
- **Connect Device**
- **Drag Files**
- etc.

## UI/UX Considerations
- The layout should be clean and straightforward, ensuring users understand how to get started immediately.  
- Provide an option to navigate to **Settings** or **Preferences** if required (e.g., for enabling iCloud Photos).

---

# 2. Library View
Library.png

## Purpose
The main view where imported photos are displayed. Users can browse, search, and interact with their photo collection.

## Key Elements

### Navigation Sidebar (Left Pane)
Includes sections for organizing photos:
- **Library**
- **Map**
- **Recently Saved**
- **Recently Deleted**
- Collection categories such as **People & Pets**, **Trips**, **Memories**, **Featured Photos**
- Utilities: **Duplicates**, **Imports**, **Albums**, etc.

### Main Display Area

#### Photo Grid
A grid layout showing all photos, with filtering options such as:
- Year
- Month
- Day
- Collections

#### Photo Thumbnails
Small previews of each photo for quick visual browsing.

#### Date / Metadata Info
Optionally display date, time, or other metadata around the thumbnail.

### Search Bar
Allows users to find photos by keywords, tags, or metadata.

### Action Buttons
Actions available when selecting a photo:
- **View**
- **Share**
- **Edit**
- **Delete**

### Hover / Context Menu
Provides actions like:
- Add to Album
- Delete
- Edit
- Mark as Favorite

## UI/UX Considerations
- Provide smooth navigation between sections and categories.
- Support batch actions (multi-select for deletion or adding to albums).
- Include filters and sorting options for large libraries.

---

# 3. Import View
import screen.png

## Purpose
This screen allows users to import new photos from connected devices or external sources.

## Key Elements

### Device Selection Section
Displays available devices (e.g., memory cards, external drives) under a **Devices** section.

### Import Options

#### Select All / Partial Import
Users can:
- Import all new photos
- Select individual photos to import

#### Import Progress Indicator
A progress bar showing:
- How many photos have been imported
- Remaining photos
- Estimated duration (optional)

#### Checkboxes
Each photo has a checkbox allowing selection for import.

### Folder Organization Option
Users can choose to:
- **Keep Folder Organization**, or  
- Disable it for a flat import structure

### Import Action Button
Primary actions:
- **Import All New Photos**
- **Import Selected**

### Thumbnail Previews
A grid of thumbnails displaying all importable photos for review.

## UI/UX Considerations
- Grid layout should be clear and easy to navigate.
- Checkboxes must be visually distinct.
- Include a **Cancel** button to abort the import process.
- Show a clear completion or progress indicator for user clarity.

