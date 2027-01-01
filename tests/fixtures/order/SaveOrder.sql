CREATE PROCEDURE dbo.SaveOrder
    @Quantity INT
AS
BEGIN
    INSERT INTO dbo.Orders (Quantity) VALUES (@Quantity);
END;
