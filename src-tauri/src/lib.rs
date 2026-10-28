mod albums;
mod analysis;
mod apple_photos;
mod assets;
mod commands;
mod config;
mod db;
mod duplicates;
mod events;
mod export;
mod faces;
mod family;
mod fts;
mod import;
mod import_jobs;
mod library;
mod media;
mod model_store;
mod models;
mod places;
mod semantic;
mod sharing;
mod storage;
mod sync;
mod thumbnails;

use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(import::ImportState::default())
        .manage(sync::SyncEngine::default())
        .manage(analysis::AnalysisEngine::default())
        .manage(import_jobs::ImportWorker::default())
        .manage(model_store::ModelDownloads::default())
        .setup(|app| {
            sync::start(app.handle().clone());
            analysis::start(app.handle().clone());
            import_jobs::start(app.handle().clone());
            // Place names (about 150,000 cities) are preloaded in the background.
            if let Ok(dir) = app.path().resolve("resources/places", tauri::path::BaseDirectory::Resource) {
                places::configure(dir);
                std::thread::spawn(|| {
                    places::geocoder();
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::init_library,
            commands::set_library_path,
            commands::merge_library,
            commands::get_settings,
            commands::update_settings,
            commands::count_assets,
            commands::list_assets,
            commands::list_asset_ids,
            commands::list_located_assets,
            commands::get_asset,
            commands::get_asset_neighbors,
            commands::get_timeline,
            commands::timeline_samples,
            commands::list_imports,
            commands::list_albums,
            commands::create_album,
            commands::rename_album,
            commands::delete_album,
            commands::add_assets_to_album,
            commands::remove_assets_from_album,
            commands::delete_assets,
            commands::restore_assets,
            commands::purge_deleted_assets,
            commands::set_favorite,
            commands::set_hidden,
            commands::rotate_assets,
            commands::update_asset_info,
            commands::set_asset_keywords,
            commands::add_keywords,
            commands::list_keywords,
            commands::adjust_dates,
            commands::scan_import_sources,
            commands::import_clipboard_image,
            commands::import_selected_assets,
            commands::get_import_status,
            commands::pending_thumbnails,
            commands::save_generated_thumbnail,
            commands::report_thumbnail_failure,
            commands::rebuild_thumbnails,
            commands::export_assets,
            commands::list_storage_targets,
            commands::prepare_display,
            commands::family_status,
            commands::family_in_folder,
            commands::join_family,
            commands::leave_family,
            commands::add_storage_target,
            commands::update_storage_target,
            commands::remove_storage_target,
            commands::sync_now,
            commands::get_sync_status,
            commands::storage_summary,
            commands::set_offload,
            commands::fetch_original,
            commands::clear_original_cache,
            commands::scan_photos_library,
            commands::start_photos_import,
            commands::list_import_jobs,
            commands::pause_import_job,
            commands::resume_import_job,
            commands::cancel_import_job,
            commands::get_analysis_status,
            commands::analyze_now,
            commands::list_ai_models,
            commands::download_model,
            commands::cancel_model_download,
            commands::delete_model,
            commands::list_people,
            commands::list_duplicates,
            commands::merge_duplicates,
            commands::dismiss_duplicates,
            commands::rename_person,
            commands::merge_people,
            commands::set_person_hidden,
            commands::list_asset_faces,
            commands::remove_face_from_person,
            commands::name_face,
            commands::delete_face_data,
            commands::list_events,
            commands::rename_event,
            commands::merge_events,
            commands::split_event,
            commands::remove_from_event,
            commands::list_trips,
            commands::rename_trip,
            commands::set_person_birthday,
            commands::shareable_assets,
            commands::prepare_share,
            commands::share_files,
            commands::export_gallery,
            commands::list_groups,
            commands::create_group,
            commands::rename_group,
            commands::delete_group,
            commands::set_group_members,
            commands::set_group_automation,
            commands::list_share_suggestions,
            commands::suggestion_assets,
            commands::prepared_share,
            commands::close_share_suggestion,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
