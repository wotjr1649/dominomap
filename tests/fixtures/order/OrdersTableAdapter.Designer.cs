using System.Data;
using System.Data.SqlClient;

namespace Shop
{
    public partial class OrdersTableAdapter
    {
        private readonly SqlDataAdapter _adapter;

        public OrdersTableAdapter()
        {
            this._adapter = new SqlDataAdapter();
            this._adapter.InsertCommand = new SqlCommand();
            this._adapter.InsertCommand.CommandType = CommandType.StoredProcedure;
            this._adapter.InsertCommand.CommandText = "dbo.SaveOrder";
            this._adapter.InsertCommand.Parameters.Add("@Quantity", SqlDbType.Int, 0, "Quantity");
        }

        public int Update(DataTable rows)
        {
            return this._adapter.Update(rows);
        }
    }
}
