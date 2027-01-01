using System.Data;
using System.Data.SqlClient;

namespace Warehouse
{
    public partial class StockAdapter
    {
        private readonly SqlDataAdapter _adapter;

        public StockAdapter()
        {
            this._adapter = new SqlDataAdapter();

            this._adapter.SelectCommand = new SqlCommand();
            this._adapter.SelectCommand.CommandType = CommandType.StoredProcedure;
            this._adapter.SelectCommand.CommandText = "dbo.ListStock";

            this._adapter.InsertCommand = new SqlCommand();
            this._adapter.InsertCommand.CommandType = CommandType.StoredProcedure;
            this._adapter.InsertCommand.CommandText = "dbo.AddStock";
            this._adapter.InsertCommand.Parameters.Add("@StockId", SqlDbType.Int, 0, "StockId");
            this._adapter.InsertCommand.Parameters.Add("@Quantity", SqlDbType.Int, 0, "Quantity");

            this._adapter.UpdateCommand = new SqlCommand();
            this._adapter.UpdateCommand.CommandType = CommandType.StoredProcedure;
            this._adapter.UpdateCommand.CommandText = "dbo.ChangeStock";
            this._adapter.UpdateCommand.Parameters.Add("@StockId", SqlDbType.Int, 0, "StockId").SourceVersion = DataRowVersion.Original;
            this._adapter.UpdateCommand.Parameters.Add("@Quantity", SqlDbType.Int, 0, "Quantity");

            this._adapter.DeleteCommand = new SqlCommand();
            this._adapter.DeleteCommand.CommandType = CommandType.StoredProcedure;
            this._adapter.DeleteCommand.CommandText = "dbo.RemoveStock";
            this._adapter.DeleteCommand.Parameters.Add("@StockId", SqlDbType.Int, 0, "StockId").SourceVersion = DataRowVersion.Original;
        }

        public int FillBy(DataTable rows)
        {
            return this._adapter.Fill(rows);
        }

        public int Update(DataTable rows)
        {
            return this._adapter.Update(rows);
        }
    }
}
