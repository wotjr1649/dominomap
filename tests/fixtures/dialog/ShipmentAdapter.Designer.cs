using System.Data;
using System.Data.SqlClient;

namespace Dispatch
{
    public class ShipmentAdapter
    {
        private readonly SqlDataAdapter adapter = new SqlDataAdapter();

        public ShipmentAdapter()
        {
            this.adapter.InsertCommand = new SqlCommand();
            this.adapter.InsertCommand.CommandType = CommandType.StoredProcedure;
            this.adapter.InsertCommand.CommandText = "dbo.SaveShipment";
            this.adapter.InsertCommand.Parameters.Add("@ShipmentId", SqlDbType.Int, 0, "ShipmentId");
            this.adapter.InsertCommand.Parameters.Add("@Memo", SqlDbType.NVarChar, 200, "Memo");
        }

        public int Update(DataTable rows)
        {
            return this.adapter.Update(rows);
        }
    }
}
