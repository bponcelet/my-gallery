use super::*;
use crate::{
    models::{AssetQuery, AssetScope},
    storage,
};
use tempfile::{tempdir, TempDir};

/// Core Data timestamp of 2020-06-01T12:00:00Z.
const JUNE_2020_NOON_UTC: f64 = 1_591_012_800.0 - CORE_DATA_EPOCH;

fn write_png(path: &Path, shade: u8) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(32, 24, image::Rgb([shade, 0, 0])))
        .save_with_format(path, image::ImageFormat::Png)
        .unwrap();
}

/// A Photos 6+ style library: one favorite photo with title, caption,
/// keywords and an album in a folder; one hidden video; one trashed photo;
/// one photo only in iCloud.
fn sample_library(dir: &Path) -> PathBuf {
    let library = dir.join("Test Library.photoslibrary");
    write_png(&library.join("originals/A/UUID-1.jpeg"), 10);
    fs::create_dir_all(library.join("originals/B")).unwrap();
    fs::write(library.join("originals/B/UUID-2.mov"), b"not really a movie").unwrap();
    write_png(&library.join("originals/C/UUID-3.jpeg"), 30);
    fs::create_dir_all(library.join("database")).unwrap();

    let conn = Connection::open(library.join("database/Photos.sqlite")).unwrap();
    conn.execute_batch(&format!(
        "
        CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY, ZUUID TEXT, ZDIRECTORY TEXT, ZFILENAME TEXT,
          ZDATECREATED REAL, ZFAVORITE INTEGER, ZHIDDEN INTEGER, ZTRASHEDSTATE INTEGER, ZKIND INTEGER,
          ZLATITUDE REAL, ZLONGITUDE REAL);
        CREATE TABLE ZADDITIONALASSETATTRIBUTES (Z_PK INTEGER PRIMARY KEY, ZASSET INTEGER,
          ZORIGINALFILENAME TEXT, ZTITLE TEXT, ZTIMEZONEOFFSET INTEGER, ZASSETDESCRIPTION INTEGER);
        CREATE TABLE ZASSETDESCRIPTION (Z_PK INTEGER PRIMARY KEY, ZASSETATTRIBUTES INTEGER, ZLONGDESCRIPTION TEXT);
        CREATE TABLE ZKEYWORD (Z_PK INTEGER PRIMARY KEY, ZTITLE TEXT);
        CREATE TABLE Z_1KEYWORDS (Z_1ASSETATTRIBUTES INTEGER, Z_42KEYWORDS INTEGER);
        CREATE TABLE ZGENERICALBUM (Z_PK INTEGER PRIMARY KEY, ZTITLE TEXT, ZKIND INTEGER,
          ZPARENTFOLDER INTEGER, ZTRASHEDSTATE INTEGER);
        CREATE TABLE Z_28ASSETS (Z_28ALBUMS INTEGER, Z_3ASSETS INTEGER, Z_FOK_3ASSETS INTEGER);

        INSERT INTO ZASSET VALUES
          (1, 'UUID-1', 'A', 'UUID-1.jpeg', {date}, 1, 0, 0, 0, 48.8566, 2.3522),
          (2, 'UUID-2', 'B', 'UUID-2.mov', {date}, 0, 1, 0, 1, -180.0, -180.0),
          (3, 'UUID-3', 'C', 'UUID-3.jpeg', {date}, 0, 0, 1, 0, -180.0, -180.0),
          (4, 'UUID-4', 'D', 'UUID-4.heic', {date}, 0, 0, 0, 0, -180.0, -180.0);
        INSERT INTO ZADDITIONALASSETATTRIBUTES VALUES
          (11, 1, 'IMG_0001.JPG', 'Sunset', 7200, 21),
          (12, 2, 'IMG_0002.MOV', NULL, NULL, NULL),
          (13, 3, 'IMG_0003.JPG', NULL, NULL, NULL),
          (14, 4, 'IMG_0004.HEIC', NULL, NULL, NULL);
        INSERT INTO ZASSETDESCRIPTION VALUES (21, 11, 'Last evening in Rome');
        INSERT INTO ZKEYWORD VALUES (31, 'Beach'), (32, 'Family');
        INSERT INTO Z_1KEYWORDS VALUES (11, 31), (11, 32);
        INSERT INTO ZGENERICALBUM VALUES
          (40, NULL, 3999, NULL, 0),
          (41, 'Trips', 4000, 40, 0),
          (42, 'Italy', 2, 41, 0),
          (43, 'Old album', 2, 40, 1),
          (44, 'Smart album', 1507, 40, 0);
        INSERT INTO Z_28ASSETS VALUES (42, 1, 1), (43, 1, 2), (44, 2, 1);
        ",
        date = JUNE_2020_NOON_UTC
    ))
    .unwrap();
    library
}

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    conn: Connection,
    photos: PathBuf,
}

fn fixture() -> Fixture {
    let temp = tempdir().unwrap();
    let root = temp.path().join("my-library");
    storage::ensure_layout(&root).unwrap();
    let conn = db::create(&root).unwrap();
    let photos = sample_library(temp.path());
    Fixture { _temp: temp, root, conn, photos }
}

const ALL: PhotosImportOptions = PhotosImportOptions { include_hidden: true, albums: true };

#[test]
fn reads_catalog_metadata() -> Result<(), String> {
    let fx = fixture();
    let catalog = fx.photos.join("database/Photos.sqlite");
    let before = media::compute_sha256(&catalog)?;
    let library = read(&fx.photos)?;
    assert_eq!(media::compute_sha256(&catalog)?, before, "the Photos catalog is not modified");
    assert!(library.has_metadata);

    let first = &library.assets[0];
    assert_eq!(first.file_name, "IMG_0001.JPG");
    assert_eq!(first.created_at.as_deref(), Some("2020-06-01T14:00:00+02:00"));
    assert!(first.favorite && first.available && !first.trashed);
    assert_eq!(first.title.as_deref(), Some("Sunset"));
    assert_eq!(first.caption.as_deref(), Some("Last evening in Rome"));
    assert_eq!(first.keywords, vec!["Beach".to_string(), "Family".to_string()]);
    assert_eq!(first.albums, vec!["Trips / Italy".to_string()], "trashed and smart albums are ignored");
    assert_eq!(library.assets[1].media_type, "video");
    assert_eq!(first.location, Some((48.8566, 2.3522)));
    assert_eq!(library.assets[1].location, None, "-180 means unknown");

    assert_eq!(
        library.summary(),
        PhotosLibrarySummary {
            name: "Test Library".into(),
            photos: 1,
            videos: 1,
            albums: 1,
            favorites: 1,
            hidden: 1,
            trashed: 1,
            unavailable: 1,
            has_metadata: true,
        }
    );
    Ok(())
}

#[test]
fn imports_files_metadata_and_albums() -> Result<(), String> {
    crate::places::tests::install_fixture();
    let mut fx = fixture();
    let library = read(&fx.photos)?;
    let report = import(&mut fx.conn, &fx.root, &library, &ALL, true, |_, _| {})?;
    assert_eq!((report.succeeded, report.skipped), (2, 0));
    assert!(report.failed.is_empty(), "{:?}", report.failed);

    let visible = assets::list_ids(&fx.conn, &AssetQuery::scope(AssetScope::Library), 0, 10)?;
    assert_eq!(visible.len(), 1, "the hidden video is not in the library view");
    let photo = assets::get(&fx.conn, &fx.root, visible[0])?.unwrap();
    assert_eq!(photo.file_name, "IMG_0001.JPG");
    assert_eq!(photo.captured_at.as_deref(), Some("2020-06-01T14:00:00+02:00"));
    assert!(photo.favorite);
    assert_eq!(photo.title.as_deref(), Some("Sunset"));
    assert_eq!(photo.caption.as_deref(), Some("Last evening in Rome"));
    assert_eq!(photo.keywords, vec!["Beach".to_string(), "Family".to_string()]);
    assert_eq!(photo.place_name.as_deref(), Some("Paris"));
    assert_eq!(assets::count(&fx.conn, &AssetQuery::scope(AssetScope::Hidden))?, 1);

    let album = albums::list(&fx.conn)?.into_iter().find(|a| a.name == "Trips / Italy").unwrap();
    assert_eq!(album.asset_count, 1);
    let search = AssetQuery { search: Some("rome".into()), ..AssetQuery::scope(AssetScope::Library) };
    assert_eq!(assets::count(&fx.conn, &search)?, 1);

    // Importing again copies nothing and duplicates no album membership.
    let again = import(&mut fx.conn, &fx.root, &library, &ALL, true, |_, _| {})?;
    assert_eq!((again.succeeded, again.skipped), (0, 2));
    assert_eq!(albums::list(&fx.conn)?.len(), 1);
    Ok(())
}

#[test]
fn existing_assets_gain_metadata_without_losing_edits() -> Result<(), String> {
    let mut fx = fixture();
    let mut library = read(&fx.photos)?;
    let options = PhotosImportOptions { include_hidden: false, albums: false };
    import(&mut fx.conn, &fx.root, &library, &options, true, |_, _| {})?;
    let id = assets::list_ids(&fx.conn, &AssetQuery::scope(AssetScope::Library), 0, 1)?[0];
    assets::update_info(&fx.conn, id, Some("My title".into()), None)?;

    library.assets[0].keywords.push("Rome".into());
    let report = import(&mut fx.conn, &fx.root, &library, &ALL, true, |_, _| {})?;
    assert_eq!((report.succeeded, report.skipped), (1, 1), "the hidden video is new, the photo exists");
    let photo = assets::get(&fx.conn, &fx.root, id)?.unwrap();
    assert_eq!(photo.title.as_deref(), Some("My title"), "existing title kept");
    assert!(photo.keywords.contains(&"Rome".to_string()));
    assert_eq!(albums::list(&fx.conn)?[0].asset_count, 1, "album membership added");
    Ok(())
}

#[test]
fn libraries_without_catalog_import_files() -> Result<(), String> {
    let temp = tempdir().map_err(|e| e.to_string())?;
    let library = temp.path().join("Old.photoslibrary");
    write_png(&library.join("Masters/2014/05/03/IMG_9.png"), 90);
    let read_back = read(&library)?;
    assert!(!read_back.has_metadata);
    assert_eq!(read_back.assets.len(), 1);
    assert_eq!(read_back.assets[0].file_name, "IMG_9.png");
    assert!(read(temp.path()).is_err(), "a folder without photos is rejected");
    Ok(())
}

#[test]
fn keeps_original_file_names_unless_the_format_changed() {
    assert!(same_format("IMG_1.JPG", "UUID.jpeg"));
    assert!(!same_format("IMG_1.HEIC", "UUID.jpeg"));
}
