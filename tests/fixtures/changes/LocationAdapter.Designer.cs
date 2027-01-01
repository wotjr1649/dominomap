using System.Data;
using System.Data.SqlClient;

namespace Warehouse
{
    public partial class LocationAdapter
    {
        private readonly SqlDataAdapter _adapter;

        public LocationAdapter()
        {
            this._adapter = new SqlDataAdapter();
            this._adapter.SelectCommand = new SqlCommand();
            this._adapter.SelectCommand.CommandType = CommandType.StoredProcedure;
            this._adapter.SelectCommand.CommandText = "dbo.ListLocations";
        }

        public int FillBy(DataTable rows)
        {
            return this._adapter.Fill(rows);
        }
    }
}
