CREATE TABLE dbo.Shipments (
    ShipmentId INT PRIMARY KEY,
    Memo NVARCHAR(200)
);
GO
CREATE PROCEDURE dbo.SaveShipment
    @ShipmentId INT,
    @Memo NVARCHAR(200)
AS
BEGIN
    INSERT INTO dbo.Shipments (ShipmentId, Memo) VALUES (@ShipmentId, @Memo);
END;
