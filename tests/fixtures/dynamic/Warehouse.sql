CREATE TABLE dbo.StockCatalog (id int);
CREATE TABLE dbo.StockLive (id int);
CREATE TABLE dbo.StockArchive (id int);
CREATE TABLE dbo.UnusedStock (id int);
GO

CREATE PROCEDURE dbo.LookupStock @detailTable nvarchar(128) AS
BEGIN
    SELECT id FROM dbo.StockCatalog;
    DECLARE @source nvarchar(128) = N'dbo.';
    SET @source += N'StockLive';
    DECLARE @sql nvarchar(max);
    SET @sql = N'SELECT s.id FROM ' + @source;
    SET @sql += N' AS s JOIN ' + @detailTable + N' AS d ON s.id = d.id';
    DECLARE @unused nvarchar(max) = N'SELECT id FROM dbo.UnusedStock';
    EXEC sys.sp_executesql @stmt = @sql;
END;
