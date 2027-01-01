CREATE TABLE dbo.Stock (
    StockId INT PRIMARY KEY,
    Quantity INT NOT NULL
);
GO
CREATE TABLE dbo.Locations (
    LocationId INT PRIMARY KEY
);
GO
CREATE PROCEDURE dbo.ListStock
AS
BEGIN
    SELECT StockId, Quantity FROM dbo.Stock;
END;
GO
CREATE PROCEDURE dbo.ListLocations
AS
BEGIN
    SELECT LocationId FROM dbo.Locations;
END;
GO
CREATE PROCEDURE dbo.AddStock
    @StockId INT,
    @Quantity INT
AS
BEGIN
    INSERT INTO dbo.Stock (StockId, Quantity) VALUES (@StockId, @Quantity);
END;
GO
CREATE PROCEDURE dbo.ChangeStock
    @StockId INT,
    @Quantity INT
AS
BEGIN
    UPDATE dbo.Stock SET Quantity = @Quantity WHERE StockId = @StockId;
END;
GO
CREATE PROCEDURE dbo.RemoveStock
    @StockId INT
AS
BEGIN
    DELETE FROM dbo.Stock WHERE StockId = @StockId;
END;
