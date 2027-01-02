// Unbound's flat C API over PhysX 4.1 (the release the Unity 6000.0 Editor runs) for the managed 3D
// physics (UnityEngine.Physics).
//
// The API is the one native/unbound_box3d.c had (the managed binding is shared): worlds are uint32_t
// ids (a scene each), bodies and shapes uint64_t (their PxRigidActor* and PxShape*). Vectors and
// quaternions are {x, y, z} and {x, y, z, w}: Unity's Vector3 and Quaternion, PhysX's PxVec3 and
// PxQuat. The scene is set up as Unity sets up its own (PCM contacts, patch friction, PGS, sweep and
// prune, CCD available, contact offset 0.01, 6 position and 1 velocity solver iterations).
//
// PhysX's symbols stay hidden (-fvisibility=hidden); only the ua3_ functions are exported.

#include "PxPhysicsAPI.h"
#include "vehicle/PxVehicleSDK.h"
#include "vehicle/PxVehicleNoDrive.h"
#include "vehicle/PxVehicleUpdate.h"
#include "vehicle/PxVehicleUtilSetup.h"
#include "vehicle/PxVehicleTireFriction.h"
#include "PxVehicleSuspWheelTire4.h"
#include "characterkinematic/PxCapsuleController.h"
#include "characterkinematic/PxControllerManager.h"

#include <atomic>
#include <cstdint>
#include <cstdlib>
#if !defined( _WIN32 )
	#include <csignal>
	#if !defined( __ANDROID__ )
		#include <execinfo.h>
	#endif
	#include <unistd.h>
#endif
#include <cmath>
#include <condition_variable>
#include <cstdio>
#include <cstring>
#include <map>
#include <mutex>
#include <set>
#include <tuple>
#include <utility>
#include <vector>
#include <algorithm>

using namespace physx;

#if defined( _WIN32 )
	#define UA3_API extern "C" __declspec( dllexport )
#else
	#define UA3_API extern "C" __attribute__( ( visibility( "default" ) ) )
#endif

// The version of this API; the managed side checks it.
#define UA3_VERSION 29

struct ua3_scene_def
{
	int solverType, frictionType, contactPairsMode;
	int enableEnhancedDeterminism, enablePcm, improvedPatchFriction;
	int ccdDiscreteDynamicTargets, deferIdleScene;
};
static_assert( sizeof( ua3_scene_def ) == 32, "scene settings must match the managed binding" );

// Vectors and quaternions cross the API as plain structs: PxVec3 and PxQuat have user-defined
// copy constructors, which the C ABI passes by reference instead of in registers.
struct ua3_vec3
{
	float x, y, z;
	ua3_vec3() = default;
	ua3_vec3( const PxVec3& v ) : x( v.x ), y( v.y ), z( v.z ) {}
	operator PxVec3() const
	{
		return PxVec3( x, y, z );
	}
};

struct ua3_quat
{
	float x, y, z, w;
	operator PxQuat() const
	{
		return PxQuat( x, y, z, w );
	}
};

inline PxQuat safe_normalized_quat( const PxQuat& q )
{
	const float magSq = q.magnitudeSquared();
	if ( !( magSq > 1e-12f ) || !std::isfinite( magSq ) )
	{
		return PxQuat( PxIdentity );
	}
	return q.getNormalized();
}

namespace
{
// ------------------------------------------------------------------------------------ the SDK

class ErrorCallback : public PxErrorCallback
{
public:
	void reportError( PxErrorCode::Enum code, const char* message, const char* file, int line ) override
	{
		if ( code == PxErrorCode::eDEBUG_INFO || code == PxErrorCode::eDEBUG_WARNING || code == PxErrorCode::ePERF_WARNING )
		{
			return;
		}
		std::fprintf( stderr, "PhysX: %s (%s:%d)\n", message, file, line );
	}
};

// Writer-preferring reader-writer lock with a lock-free atomic fast path for uncontended
// readers and writers (avoiding libc++ std::shared_timed_mutex's internal mutex lock/unlock
// on every FFI entry).
class FastSharedMutex
{
	static constexpr uint32_t WRITER_ACTIVE = 1u << 31;
	static constexpr uint32_t WRITER_WAITING = 1u << 30;
	static constexpr uint32_t READER_WAITING = 1u << 29;
	static constexpr uint32_t READER_MASK = ( 1u << 29 ) - 1u;

	std::atomic<uint32_t> m_state{ 0 };
	std::mutex m_waitMutex;
	std::condition_variable m_readerCv;
	std::condition_variable m_writerCv;
	uint32_t m_waitingWriters = 0;
	uint32_t m_waitingReaders = 0;

	void lock_shared_slow()
	{
		std::unique_lock<std::mutex> lk( m_waitMutex );
		++m_waitingReaders;
		for ( ;; )
		{
			m_state.fetch_or( READER_WAITING, std::memory_order_acq_rel );
			uint32_t cur = m_state.load( std::memory_order_acquire );
			while ( ( cur & ( WRITER_ACTIVE | WRITER_WAITING ) ) == 0 )
			{
				uint32_t next = cur + 1u;
				if ( m_waitingReaders == 1u )
				{
					next &= ~READER_WAITING;
				}
				if ( m_state.compare_exchange_weak( cur, next, std::memory_order_acquire, std::memory_order_relaxed ) )
				{
					--m_waitingReaders;
					return;
				}
			}
			m_readerCv.wait( lk );
		}
	}

	void unlock_shared_slow()
	{
		std::lock_guard<std::mutex> lk( m_waitMutex );
		m_writerCv.notify_one();
	}

	void lock_slow()
	{
		std::unique_lock<std::mutex> lk( m_waitMutex );
		++m_waitingWriters;
		m_state.fetch_or( WRITER_WAITING, std::memory_order_acq_rel );
		for ( ;; )
		{
			uint32_t cur = m_state.load( std::memory_order_acquire );
			while ( ( cur & ( WRITER_ACTIVE | READER_MASK ) ) == 0 )
			{
				uint32_t next = ( cur & READER_WAITING ) | WRITER_ACTIVE | ( m_waitingWriters > 1u ? WRITER_WAITING : 0u );
				if ( m_state.compare_exchange_weak( cur, next, std::memory_order_acquire, std::memory_order_relaxed ) )
				{
					--m_waitingWriters;
					return;
				}
			}
			m_writerCv.wait( lk );
		}
	}

	void unlock_slow()
	{
		std::unique_lock<std::mutex> lk( m_waitMutex );
		const bool hasWaitingWriters = m_waitingWriters > 0;
		const bool hasWaitingReaders = m_waitingReaders > 0;
		uint32_t cur = m_state.load( std::memory_order_relaxed );
		for ( ;; )
		{
			uint32_t next = cur & ~WRITER_ACTIVE;
			if ( !hasWaitingWriters )
			{
				next &= ~WRITER_WAITING;
				if ( hasWaitingReaders )
				{
					next &= ~READER_WAITING;
				}
			}
			if ( m_state.compare_exchange_weak( cur, next, std::memory_order_release, std::memory_order_relaxed ) )
			{
				break;
			}
		}
		if ( hasWaitingWriters )
		{
			m_writerCv.notify_one();
		}
		else if ( hasWaitingReaders )
		{
			m_readerCv.notify_all();
		}
	}

public:
	void lock_shared()
	{
		uint32_t cur = m_state.load( std::memory_order_relaxed );
		while ( ( cur & ( WRITER_ACTIVE | WRITER_WAITING ) ) == 0 )
		{
			if ( m_state.compare_exchange_weak( cur, cur + 1u, std::memory_order_acquire, std::memory_order_relaxed ) )
			{
				return;
			}
		}
		lock_shared_slow();
	}

	void unlock_shared()
	{
		const uint32_t prev = m_state.fetch_sub( 1u, std::memory_order_acq_rel );
		if ( ( prev & READER_MASK ) == 1u && ( prev & WRITER_WAITING ) != 0 )
		{
			unlock_shared_slow();
		}
	}

	void lock()
	{
		uint32_t expected = 0u;
		if ( m_state.compare_exchange_strong( expected, WRITER_ACTIVE, std::memory_order_acquire, std::memory_order_relaxed ) )
		{
			return;
		}
		lock_slow();
	}

	void unlock()
	{
		uint32_t expected = WRITER_ACTIVE;
		if ( m_state.compare_exchange_strong( expected, 0u, std::memory_order_release, std::memory_order_relaxed ) )
		{
			return;
		}
		unlock_slow();
	}
};

using SharedMutex = FastSharedMutex;

// Lock ordering:
//   1. s_stateMutex (shared for concurrent queries/reads & per-scene ops; unique for global table / SDK / material mutations)
//   2. PxScene RW lock (lockRead / lockWrite; multiple scenes ordered by pointer address)
// s_cookingMutex is never held simultaneously with s_stateMutex or any PxScene lock.
// Per-thread lock depth counters make shared locks safely re-entrant (e.g. when ContactModifyEvent
// invoked during ua3_world_step calls ua3_shape_contact_face_index or a read query on the same thread)
// without C++ shared_mutex recursive-lock UB or writer-starvation deadlocks, and prevent shared->unique
// self-deadlocks if a callback attempts structural mutation.
SharedMutex s_stateMutex;
std::mutex s_cookingMutex;
std::atomic<bool> s_sdkReady{ false };
thread_local int s_stateSharedDepth = 0;
thread_local int s_stateUniqueDepth = 0;

struct StateSharedGuard
{
	bool acquired = false;
	StateSharedGuard()
	{
		if ( s_stateSharedDepth == 0 && s_stateUniqueDepth == 0 )
		{
			s_stateMutex.lock_shared();
			acquired = true;
		}
		++s_stateSharedDepth;
	}
	~StateSharedGuard()
	{
		--s_stateSharedDepth;
		if ( acquired )
		{
			s_stateMutex.unlock_shared();
		}
	}
	StateSharedGuard( const StateSharedGuard& ) = delete;
	StateSharedGuard& operator=( const StateSharedGuard& ) = delete;
};

struct StateUniqueGuard
{
	bool locked = false;
	bool acquired = false;
	StateUniqueGuard()
	{
		if ( s_stateUniqueDepth > 0 )
		{
			++s_stateUniqueDepth;
			locked = true;
			return;
		}
		if ( s_stateSharedDepth > 0 )
		{
			return;
		}
		s_stateMutex.lock();
		++s_stateUniqueDepth;
		locked = true;
		acquired = true;
	}
	~StateUniqueGuard()
	{
		if ( locked )
		{
			--s_stateUniqueDepth;
			if ( acquired )
			{
				s_stateMutex.unlock();
			}
		}
	}
	explicit operator bool() const
	{
		return locked;
	}
	StateUniqueGuard( const StateUniqueGuard& ) = delete;
	StateUniqueGuard& operator=( const StateUniqueGuard& ) = delete;
};

struct SceneReadGuard
{
	PxScene* scene;
	explicit SceneReadGuard( PxScene* s ) : scene( s )
	{
		if ( scene != nullptr ) scene->lockRead();
	}
	~SceneReadGuard()
	{
		if ( scene != nullptr ) scene->unlockRead();
	}
	SceneReadGuard( const SceneReadGuard& ) = delete;
	SceneReadGuard& operator=( const SceneReadGuard& ) = delete;
};

struct SceneWriteGuard
{
	PxScene* scene;
	explicit SceneWriteGuard( PxScene* s ) : scene( s )
	{
		if ( scene != nullptr ) scene->lockWrite();
	}
	~SceneWriteGuard()
	{
		if ( scene != nullptr ) scene->unlockWrite();
	}
	SceneWriteGuard( const SceneWriteGuard& ) = delete;
	SceneWriteGuard& operator=( const SceneWriteGuard& ) = delete;
};

struct DualSceneReadGuard
{
	PxScene* first = nullptr;
	PxScene* second = nullptr;
	DualSceneReadGuard( PxScene* a, PxScene* b )
	{
		if ( a == b || b == nullptr )
		{
			first = a;
		}
		else if ( a == nullptr )
		{
			first = b;
		}
		else if ( a < b )
		{
			first = a;
			second = b;
		}
		else
		{
			first = b;
			second = a;
		}
		if ( first != nullptr ) first->lockRead();
		if ( second != nullptr ) second->lockRead();
	}
	~DualSceneReadGuard()
	{
		if ( second != nullptr ) second->unlockRead();
		if ( first != nullptr ) first->unlockRead();
	}
	DualSceneReadGuard( const DualSceneReadGuard& ) = delete;
	DualSceneReadGuard& operator=( const DualSceneReadGuard& ) = delete;
};

struct DualSceneWriteGuard
{
	PxScene* first = nullptr;
	PxScene* second = nullptr;
	DualSceneWriteGuard( PxScene* a, PxScene* b )
	{
		if ( a == b || b == nullptr )
		{
			first = a;
		}
		else if ( a == nullptr )
		{
			first = b;
		}
		else if ( a < b )
		{
			first = a;
			second = b;
		}
		else
		{
			first = b;
			second = a;
		}
		if ( first != nullptr ) first->lockWrite();
		if ( second != nullptr ) second->lockWrite();
	}
	~DualSceneWriteGuard()
	{
		if ( second != nullptr ) second->unlockWrite();
		if ( first != nullptr ) first->unlockWrite();
	}
	DualSceneWriteGuard( const DualSceneWriteGuard& ) = delete;
	DualSceneWriteGuard& operator=( const DualSceneWriteGuard& ) = delete;
};

PxDefaultAllocator s_allocator;
ErrorCallback s_errors;
PxFoundation* s_foundation = nullptr;
PxPhysics* s_physics = nullptr;
PxCooking* s_cooking = nullptr;
PxDefaultCpuDispatcher* s_dispatcher = nullptr;
PxMaterial* s_defaultMaterial = nullptr;
PxVehicleDrivableSurfaceToTireFrictionPairs* s_frictionPairs = nullptr;
bool s_extensionsInit = false;
bool s_vehicleSdkInit = false;

// A material per (static friction, dynamic friction, bounce, combine modes); Unity's combine modes
// are PhysX's (0 average, 1 minimum, 2 multiply, 3 maximum; of two the larger wins).
std::map<std::tuple<float, float, float, int>, PxMaterial*> s_materials;
bool s_improvedPatchFriction = false;

void release_materials_locked()
{
	for ( const auto& entry : s_materials )
	{
		if ( entry.second != nullptr )
		{
			entry.second->release();
		}
	}
	s_materials.clear();
}

void sdk_shutdown_locked()
{
	s_sdkReady.store( false, std::memory_order_release );
	release_materials_locked();
	if ( s_defaultMaterial != nullptr )
	{
		s_defaultMaterial->release();
		s_defaultMaterial = nullptr;
	}
	if ( s_frictionPairs != nullptr )
	{
		s_frictionPairs->release();
		s_frictionPairs = nullptr;
	}
	if ( s_dispatcher != nullptr )
	{
		s_dispatcher->release();
		s_dispatcher = nullptr;
	}
	if ( s_cooking != nullptr )
	{
		s_cooking->release();
		s_cooking = nullptr;
	}
	if ( s_vehicleSdkInit )
	{
		PxCloseVehicleSDK();
		s_vehicleSdkInit = false;
	}
	if ( s_extensionsInit )
	{
		PxCloseExtensions();
		s_extensionsInit = false;
	}
	if ( s_physics != nullptr )
	{
		s_physics->release();
		s_physics = nullptr;
	}
	if ( s_foundation != nullptr )
	{
		s_foundation->release();
		s_foundation = nullptr;
	}
}

// Unity's defaults (Physics settings).
float s_contactOffset = 0.01f;
float s_sleepThreshold = 0.005f;
float s_maxDepenetration = 10.0f;
float s_maxAngularVelocity = 50.0f;
int s_positionIterations = 6;
int s_velocityIterations = 1;

#if defined( __ANDROID__ )
// PhysX's Unix thread implementation queries CPU count via android_getCpuCount on Android.
extern "C" int android_getCpuCount( void )
{
	long n = sysconf( _SC_NPROCESSORS_ONLN );
	return n > 0 ? static_cast<int>( n ) : 1;
}
#endif

#if !defined( _WIN32 ) && !defined( __ANDROID__ )
// UA3_DEBUG_CRASH=1: a crash in native code prints its stack (addresses for addr2line) to stderr.
void crash_handler( int signal )
{
	void* frames[64];
	int count = backtrace( frames, 64 );
	char line[64];
	int n = std::snprintf( line, sizeof( line ), "ua3: signal %d\n", signal );
	(void)!write( 2, line, static_cast<size_t>( n ) );
	backtrace_symbols_fd( frames, count, 2 );
	_exit( 128 + signal );
}
#endif

// Caller must hold unique_lock on s_stateMutex.
bool sdk_locked()
{
	if ( s_foundation != nullptr && s_physics != nullptr && s_cooking != nullptr && s_dispatcher != nullptr &&
		 s_defaultMaterial != nullptr && s_frictionPairs != nullptr )
	{
		s_sdkReady.store( true, std::memory_order_release );
		return true;
	}
	// Clean up any partial state before attempting initialization.
	sdk_shutdown_locked();
#if !defined( _WIN32 ) && !defined( __ANDROID__ )
	// Never overwrite CoreCLR's SIGSEGV handler unless explicitly opted in via a truthy UA3_DEBUG_CRASH.
	const char* debugCrash = std::getenv( "UA3_DEBUG_CRASH" );
	if ( debugCrash != nullptr && debugCrash[0] != '\0' && std::strcmp( debugCrash, "0" ) != 0 )
	{
		std::signal( SIGSEGV, crash_handler );
		std::signal( SIGABRT, crash_handler );
	}
#endif
	s_foundation = PxCreateFoundation( PX_PHYSICS_VERSION, s_allocator, s_errors );
	if ( s_foundation == nullptr )
	{
		sdk_shutdown_locked();
		return false;
	}
	// Suppress PhysX debug and performance diagnostics (including the 0-tolerance mesh welding
	// debug warning when cooking with eWELD_VERTICES), matching the Unity 6000.0.71f1 Editor.
	s_foundation->setErrorLevel( static_cast<PxErrorCode::Enum>(
		~( PxErrorCode::eDEBUG_INFO | PxErrorCode::eDEBUG_WARNING | PxErrorCode::ePERF_WARNING ) ) );
	PxTolerancesScale scale;
	s_physics = PxCreatePhysics( PX_PHYSICS_VERSION, *s_foundation, scale, false, nullptr );
	if ( s_physics == nullptr )
	{
		sdk_shutdown_locked();
		return false;
	}
	if ( !PxInitExtensions( *s_physics, nullptr ) )
	{
		sdk_shutdown_locked();
		return false;
	}
	s_extensionsInit = true;
	// Vehicles as Unity sets them up: y up, z forward, velocity changes on the chassis.
	if ( !PxInitVehicleSDK( *s_physics ) )
	{
		sdk_shutdown_locked();
		return false;
	}
	s_vehicleSdkInit = true;
	PxVehicleSetBasisVectors( PxVec3( 0.0f, 1.0f, 0.0f ), PxVec3( 0.0f, 0.0f, 1.0f ) );
	PxVehicleSetUpdateMode( PxVehicleUpdateMode::eVELOCITY_CHANGE );
	PxCookingParams params( scale );
	// Unity's cooking: welding and cleaning on, the fast midphase.
	params.meshPreprocessParams = PxMeshPreprocessingFlags( PxMeshPreprocessingFlag::eWELD_VERTICES );
	params.meshWeldTolerance = 0.0f;
	params.midphaseDesc = PxMeshMidPhase::eBVH34;
	s_cooking = PxCreateCooking( PX_PHYSICS_VERSION, *s_foundation, params );
	// All tasks on the stepping thread: deterministic, as the managed side expects.
	s_dispatcher = PxDefaultCpuDispatcherCreate( 0 );
	s_defaultMaterial = s_physics->createMaterial( 0.6f, 0.6f, 0.0f );
	s_frictionPairs = PxVehicleDrivableSurfaceToTireFrictionPairs::allocate( 1, 1 );
	if ( s_frictionPairs != nullptr )
	{
		PxVehicleDrivableSurfaceType type;
		type.mType = 0;
		const PxMaterial* none[1] = { nullptr };
		s_frictionPairs->setup( 1, 1, none, &type );
		s_frictionPairs->setTypePairFriction( 0, 0, 1.0f );
	}
	if ( s_cooking == nullptr || s_dispatcher == nullptr || s_defaultMaterial == nullptr || s_frictionPairs == nullptr )
	{
		sdk_shutdown_locked();
		return false;
	}
	s_sdkReady.store( true, std::memory_order_release );
	return true;
}

bool ensure_sdk()
{
	if ( s_sdkReady.load( std::memory_order_acquire ) )
	{
		return true;
	}
	StateUniqueGuard lock;
	if ( !lock )
	{
		return false;
	}
	return sdk_locked();
}

// ------------------------------------------------------------------------------------- shapes

// What a shape carries besides its PhysX state.
struct ShapeInfo
{
	float density;
	bool contactEvents;
	bool sensorEvents;
	int ignores; // how many ignored pairs it is in
	int layers = 0; // LayerOverride | LayerNoContacts | LayerModifiable, as the filter calls pass them
	PxScene* scene = nullptr; // owning scene for lock-order-safe lookup before calling PxShape::getActor()
	uint64_t contactEpoch = 0;
	uint32_t contactHead = UINT32_MAX;
	uint32_t contactPairCount = 0;
};

// ua3_shape_def.layerFlags, ua3_shape_set_filter and the controller calls: the collider has
// include/exclude layers (its own or its body's), contacts nothing (detectCollisions off), or
// has modifiable contacts (Collider.hasModifiableContacts).
enum : int
{
	LayerOverride = 1,
	LayerNoContacts = 2,
	LayerModifiable = 4,
	LayerContactReports = 8,
};

// Simulation filter data: word0 the category (the layer's bit), word1 the mask (the layers this
// collider decides to contact), word2 flags, word3 the collider's layerOverridePriority.
// word2 bits 3-4 carry the body's collision detection mode, so the filter shader can decide
// which pairs get sweep CCD; bit 5 marks a collider of an actor that has no mode (a character
// controller's); bits 6-9 carry the ShapeInfo layer flags.
enum : PxU32
{
	FlagContactEvents = 1,
	FlagSensorEvents = 2,
	FlagIgnores = 4,
	FlagCcdShift = 3,
	FlagCcdMask = 3u << FlagCcdShift,
	FlagCcdModeless = 32,
	FlagLayerOverride = 64,
	FlagNoContacts = 128,
	FlagModifiable = 256,
	FlagContactReports = 512,
};

// Whether two colliders' layers let them meet (Collider.layerOverridePriority, 6000.0 Scripting
// API): each decides from its mask; when they disagree, the one with include/exclude layers
// decides, or of two such the higher priority. Equal priorities create no contact (documented);
// controller moves count them as a hit (measured, 6000.0.71f1).
bool layers_meet( const PxFilterData& a, const PxFilterData& b, bool tie )
{
	bool da = ( a.word1 & b.word0 ) != 0, db = ( b.word1 & a.word0 ) != 0;
	if ( da == db )
	{
		return da;
	}
	bool oa = ( a.word2 & FlagLayerOverride ) != 0, ob = ( b.word2 & FlagLayerOverride ) != 0;
	if ( oa != ob )
	{
		return oa ? da : db;
	}
	if ( !oa )
	{
		return false;
	}
	PxI32 pa = static_cast<PxI32>( a.word3 ), pb = static_cast<PxI32>( b.word3 );
	return pa == pb ? tie : pa > pb ? da : db;
}

// Unity's CollisionDetectionMode values, as ua3_body_set_bullet and ua3_body_def.isBullet carry them.
enum : PxU32
{
	CcdDiscrete = 0,
	CcdContinuous = 1,
	CcdContinuousDynamic = 2,
	CcdContinuousSpeculative = 3,
};

inline size_t mix_ptr_hash( uintptr_t v )
{
	uint64_t h = static_cast<uint64_t>( v );
	h ^= h >> 33;
	h *= 0xff51afd7ed558ccdULL;
	h ^= h >> 33;
	return static_cast<size_t>( h );
}

// Open-addressed power-of-2 pointer set avoiding per-node heap allocations and prime modulo
// on every body_of / shape_of lookup. Sentinels: 0 = empty, 1 = tombstone.
template <typename T>
class FlatPtrSet
{
	std::vector<uintptr_t> m_slots;
	size_t m_size = 0;
	size_t m_used = 0;

	void rehash( size_t newCap )
	{
		std::vector<uintptr_t> old;
		old.swap( m_slots );
		m_slots.assign( newCap, 0 );
		m_size = 0;
		m_used = 0;
		const size_t mask = newCap - 1;
		for ( uintptr_t key : old )
		{
			if ( key <= 1 ) continue;
			size_t idx = mix_ptr_hash( key ) & mask;
			while ( m_slots[idx] != 0 ) idx = ( idx + 1 ) & mask;
			m_slots[idx] = key;
			++m_size;
			++m_used;
		}
	}

public:
	bool contains( const T* ptr ) const
	{
		if ( ptr == nullptr || m_size == 0 ) return false;
		const uintptr_t key = reinterpret_cast<uintptr_t>( ptr );
		if ( key <= 1 ) return false;
		const size_t mask = m_slots.size() - 1;
		size_t idx = mix_ptr_hash( key ) & mask;
		for ( ;; )
		{
			const uintptr_t slot = m_slots[idx];
			if ( slot == key ) return true;
			if ( slot == 0 ) return false;
			idx = ( idx + 1 ) & mask;
		}
	}

	size_t count( const T* ptr ) const
	{
		return contains( ptr ) ? 1u : 0u;
	}

	bool empty() const
	{
		return m_size == 0;
	}

	void insert( T* ptr )
	{
		if ( ptr == nullptr ) return;
		const uintptr_t key = reinterpret_cast<uintptr_t>( ptr );
		if ( key <= 1 ) return;
		if ( m_slots.empty() )
		{
			rehash( 64 );
		}
		else if ( ( m_used + 1 ) * 10 >= m_slots.size() * 7 )
		{
			const size_t newCap = m_size * 10 >= m_slots.size() * 5 ? m_slots.size() * 2 : m_slots.size();
			rehash( newCap );
		}
		const size_t mask = m_slots.size() - 1;
		size_t idx = mix_ptr_hash( key ) & mask;
		size_t firstTombstone = ~size_t( 0 );
		for ( ;; )
		{
			const uintptr_t slot = m_slots[idx];
			if ( slot == key ) return;
			if ( slot == 0 )
			{
				if ( firstTombstone != ~size_t( 0 ) )
				{
					m_slots[firstTombstone] = key;
				}
				else
				{
					m_slots[idx] = key;
					++m_used;
				}
				++m_size;
				return;
			}
			if ( slot == 1 && firstTombstone == ~size_t( 0 ) )
			{
				firstTombstone = idx;
			}
			idx = ( idx + 1 ) & mask;
		}
	}

	void erase( T* ptr )
	{
		if ( ptr == nullptr || m_size == 0 ) return;
		const uintptr_t key = reinterpret_cast<uintptr_t>( ptr );
		if ( key <= 1 ) return;
		const size_t mask = m_slots.size() - 1;
		size_t idx = mix_ptr_hash( key ) & mask;
		for ( ;; )
		{
			const uintptr_t slot = m_slots[idx];
			if ( slot == key )
			{
				m_slots[idx] = 1;
				--m_size;
				return;
			}
			if ( slot == 0 ) return;
			idx = ( idx + 1 ) & mask;
		}
	}

	template <typename Fn>
	void for_each( Fn&& fn ) const
	{
		if ( m_size == 0 ) return;
		for ( uintptr_t key : m_slots )
		{
			if ( key > 1 ) fn( reinterpret_cast<T*>( key ) );
		}
	}
};

template <typename K, typename V>
class FlatPtrMap
{
	struct Entry
	{
		uintptr_t key = 0;
		V value{};
	};
	std::vector<Entry> m_slots;
	size_t m_size = 0;
	size_t m_used = 0;

	void rehash( size_t newCap )
	{
		std::vector<Entry> old;
		old.swap( m_slots );
		m_slots.assign( newCap, Entry{} );
		m_size = 0;
		m_used = 0;
		const size_t mask = newCap - 1;
		for ( const Entry& e : old )
		{
			if ( e.key <= 1 ) continue;
			size_t idx = mix_ptr_hash( e.key ) & mask;
			while ( m_slots[idx].key != 0 ) idx = ( idx + 1 ) & mask;
			m_slots[idx] = e;
			++m_size;
			++m_used;
		}
	}

public:
	bool find( const K* ptr, V* outValue ) const
	{
		if ( ptr == nullptr || m_size == 0 ) return false;
		const uintptr_t key = reinterpret_cast<uintptr_t>( ptr );
		if ( key <= 1 ) return false;
		const size_t mask = m_slots.size() - 1;
		size_t idx = mix_ptr_hash( key ) & mask;
		for ( ;; )
		{
			const uintptr_t slotKey = m_slots[idx].key;
			if ( slotKey == key )
			{
				if ( outValue != nullptr ) *outValue = m_slots[idx].value;
				return true;
			}
			if ( slotKey == 0 ) return false;
			idx = ( idx + 1 ) & mask;
		}
	}

	void insert_or_assign( K* ptr, V value )
	{
		if ( ptr == nullptr ) return;
		const uintptr_t key = reinterpret_cast<uintptr_t>( ptr );
		if ( key <= 1 ) return;
		if ( m_slots.empty() )
		{
			rehash( 64 );
		}
		else if ( ( m_used + 1 ) * 10 >= m_slots.size() * 7 )
		{
			const size_t newCap = m_size * 10 >= m_slots.size() * 5 ? m_slots.size() * 2 : m_slots.size();
			rehash( newCap );
		}
		const size_t mask = m_slots.size() - 1;
		size_t idx = mix_ptr_hash( key ) & mask;
		size_t firstTombstone = ~size_t( 0 );
		for ( ;; )
		{
			const uintptr_t slotKey = m_slots[idx].key;
			if ( slotKey == key )
			{
				m_slots[idx].value = value;
				return;
			}
			if ( slotKey == 0 )
			{
				const size_t dst = firstTombstone != ~size_t( 0 ) ? firstTombstone : idx;
				if ( firstTombstone == ~size_t( 0 ) ) ++m_used;
				m_slots[dst].key = key;
				m_slots[dst].value = value;
				++m_size;
				return;
			}
			if ( slotKey == 1 && firstTombstone == ~size_t( 0 ) )
			{
				firstTombstone = idx;
			}
			idx = ( idx + 1 ) & mask;
		}
	}

	void erase( K* ptr )
	{
		if ( ptr == nullptr || m_size == 0 ) return;
		const uintptr_t key = reinterpret_cast<uintptr_t>( ptr );
		if ( key <= 1 ) return;
		const size_t mask = m_slots.size() - 1;
		size_t idx = mix_ptr_hash( key ) & mask;
		for ( ;; )
		{
			const uintptr_t slotKey = m_slots[idx].key;
			if ( slotKey == key )
			{
				m_slots[idx].key = 1;
				m_slots[idx].value = V{};
				--m_size;
				return;
			}
			if ( slotKey == 0 ) return;
			idx = ( idx + 1 ) & mask;
		}
	}

	template <typename Fn>
	void erase_if( Fn&& pred )
	{
		if ( m_size == 0 ) return;
		for ( Entry& e : m_slots )
		{
			if ( e.key > 1 && pred( reinterpret_cast<K*>( e.key ), e.value ) )
			{
				e.key = 1;
				e.value = V{};
				--m_size;
			}
		}
	}
};

FlatPtrSet<PxRigidActor> s_bodies;
FlatPtrSet<PxShape> s_shapes;
FlatPtrMap<PxJoint, PxScene*> s_joints;

ShapeInfo* info( const PxShape* shape )
{
	return static_cast<ShapeInfo*>( shape->userData );
}

uint64_t pack( const void* p )
{
	return static_cast<uint64_t>( reinterpret_cast<uintptr_t>( p ) );
}

PxRigidActor* body_of( uint64_t id )
{
	PxRigidActor* actor = reinterpret_cast<PxRigidActor*>( static_cast<uintptr_t>( id ) );
	return s_bodies.count( actor ) ? actor : nullptr;
}

PxRigidDynamic* dynamic_of( uint64_t id )
{
	PxRigidActor* actor = body_of( id );
	return actor != nullptr ? actor->is<PxRigidDynamic>() : nullptr;
}

// A body keeps its collision detection mode in its actor's userData, which nothing else uses for
// bodies (statics keep Discrete). Another actor (a character controller's) has no mode.
PxU32 ccd_bits( const PxRigidActor* actor )
{
	if ( actor == nullptr )
	{
		return 0u;
	}
	if ( !s_bodies.count( const_cast<PxRigidActor*>( actor ) ) )
	{
		return FlagCcdModeless;
	}
	return ( static_cast<PxU32>( reinterpret_cast<uintptr_t>( actor->userData ) ) & 3u ) << FlagCcdShift;
}

// The ray and shape casts' query flags (their hitTriggers argument): bit 0 hits triggers, bit 1
// hits the back faces of mesh triangles (Physics.queriesHitBackfaces, QueryParameters.hitBackfaces).
const int QueryHitTriggers = 1;
const int QueryHitBackfaces = 2;
const int QueryMultipleFaces = 4;
const int QuerySkipInitial = 8;
// Sweeps report an initial overlap as a hit at minus its penetration depth, along the direction
// that separates the shapes (PxHitFlag::eMTD), even for the closest hit: the particle Collision
// module's world sweep (Unity 6000.0.71f1, particlerender collide/world/inside).
const int QueryInitialDepth = 16;

// Shared by scene, collider and batch casts (Unity 6000.0.71f1, physicsccdhinge).
PxHitFlags cast_flags( PxHitFlags flags, int queryFlags )
{
	if ( queryFlags & QueryHitBackfaces )
	{
		flags |= PxHitFlag::eMESH_BOTH_SIDES;
	}
	return flags;
}

PxU32 ccd_mode_of( int value )
{
	return value >= 0 && value <= static_cast<int>( CcdContinuousSpeculative ) ? static_cast<PxU32>( value ) : CcdDiscrete;
}

// Continuous and ContinuousDynamic raise sweep CCD (which PhysX does not run for kinematic bodies,
// so they get none), ContinuousSpeculative speculative CCD; which pairs are swept is the filter
// shader's decision. Works for both PxRigidDynamic and PxArticulationLink (PxRigidBody).
void apply_ccd( PxRigidBody* body, PxU32 mode )
{
	body->userData = reinterpret_cast<void*>( static_cast<uintptr_t>( mode ) );
	PxRigidBodyFlags flags = body->getRigidBodyFlags();
	flags &= ~( PxRigidBodyFlag::eENABLE_CCD | PxRigidBodyFlag::eENABLE_SPECULATIVE_CCD );
	if ( ( mode == CcdContinuous || mode == CcdContinuousDynamic ) && !( flags & PxRigidBodyFlag::eKINEMATIC ) )
	{
		flags |= PxRigidBodyFlag::eENABLE_CCD;
	}
	if ( mode == CcdContinuousSpeculative )
	{
		flags |= PxRigidBodyFlag::eENABLE_SPECULATIVE_CCD;
	}
	if ( flags != body->getRigidBodyFlags() )
	{
		body->setRigidBodyFlags( flags );
	}
}

PxJoint* joint_of( uint64_t id, PxScene** outScene = nullptr )
{
	PxJoint* joint = reinterpret_cast<PxJoint*>( static_cast<uintptr_t>( id ) );
	PxScene* scene = nullptr;
	if ( !s_joints.find( joint, &scene ) )
	{
		return nullptr;
	}
	if ( outScene != nullptr )
	{
		*outScene = scene;
	}
	return joint;
}

PxD6Joint* d6_of( uint64_t id, PxScene** outScene = nullptr )
{
	PxJoint* joint = joint_of( id, outScene );
	return joint != nullptr ? joint->is<PxD6Joint>() : nullptr;
}

// Angular limits accept an explicit nonnegative contact distance, or -1 for the SDK default.
PxReal contact_distance( float value )
{
    return value >= 0.0f ? value : -1.0f;
}

PxShape* shape_of( uint64_t id )
{
	PxShape* shape = reinterpret_cast<PxShape*>( static_cast<uintptr_t>( id ) );
	return s_shapes.count( shape ) ? shape : nullptr;
}

PxScene* scene_of_shape( const PxShape* shape )
{
	ShapeInfo* i = shape != nullptr ? info( shape ) : nullptr;
	return i != nullptr ? i->scene : nullptr;
}

// --------------------------------------------------------------------------------- materials

void improved_patch_friction_locked( bool enabled )
{
	s_improvedPatchFriction = enabled;
	if ( s_defaultMaterial != nullptr )
	{
		s_defaultMaterial->setFlag( PxMaterialFlag::eIMPROVED_PATCH_FRICTION, enabled );
	}
	for ( const auto& entry : s_materials )
	{
		entry.second->setFlag( PxMaterialFlag::eIMPROVED_PATCH_FRICTION, enabled );
	}
}

PxMaterial* material_locked( float staticFriction, float dynamicFriction, float restitution, uint64_t modes )
{
	auto key = std::make_tuple( staticFriction, dynamicFriction, restitution, static_cast<int>( modes & 15 ) );
	auto found = s_materials.find( key );
	if ( found != s_materials.end() )
	{
		return found->second;
	}
	if ( s_physics == nullptr )
	{
		return nullptr;
	}
	PxMaterial* m = s_physics->createMaterial( staticFriction, dynamicFriction, restitution );
	if ( m == nullptr )
	{
		return s_defaultMaterial;
	}
	m->setFrictionCombineMode( static_cast<PxCombineMode::Enum>( modes & 3 ) );
	m->setRestitutionCombineMode( static_cast<PxCombineMode::Enum>( ( modes >> 2 ) & 3 ) );
	m->setFlag( PxMaterialFlag::eIMPROVED_PATCH_FRICTION, s_improvedPatchFriction );
	s_materials[key] = m;
	return m;
}

// ------------------------------------------------------------------------------------- worlds

struct ua3_pair
{
	uint64_t a, b;
};

struct ua3_contact
{
	uint64_t shapeA, shapeB;
	PxVec3 point;
	PxVec3 normal; // from A to B
	float separation;
	float normalImpulse;
	PxVec3 impulse; // as PhysX reports it (applied to the first shape of PhysX's pair)
};

// Separate SDK report buffers for the public ContactEvent API. The legacy lists and
// contact map above retain their original contents and ordering.
struct ua3_contact_point
{
    PxVec3 position;
    float separation;
    PxVec3 normal;
    uint32_t face0;
    PxVec3 impulse;
    uint32_t face1;
};
static_assert( sizeof( ua3_contact_point ) == 48, "Unity contact point layout" );
struct ua3_contact_pair
{
    uint64_t shape0, shape1;
    uint32_t start, count;
    uint16_t flags, events;
    PxVec3 impulseSum;
};
struct ua3_contact_header
{
    uint64_t actor0, actor1;
    uint32_t start, count;
    uint16_t flags;
};

struct World;

class Events : public PxSimulationEventCallback
{
public:
	World* world = nullptr;
	void onConstraintBreak( PxConstraintInfo* constraints, PxU32 count ) override;
	void onWake( PxActor**, PxU32 ) override {}
	void onSleep( PxActor**, PxU32 ) override {}
	void onAdvance( const PxRigidBody* const*, const PxTransform*, const PxU32 ) override {}
	void onContact( const PxContactPairHeader& header, const PxContactPair* pairs, PxU32 count ) override;
	void onTrigger( PxTriggerPair* pairs, PxU32 count ) override;
};

// Physics.ContactModifyEvent / ContactModifyEventCCD: PhysX's pair buffers go to managed code as
// they are (ModifiableContactPair mirrors PxContactModifyPair), on the thread that runs the
// narrow phase or CCD task. Discrete pairs come in PhysX's batches, CCD pairs one at a time.
typedef void ( *ua3_contact_modify_fn )( uint32_t world, PxContactModifyPair* pairs, uint32_t count, int ccd );
static_assert( sizeof( PxContactModifyPair ) == 104, "ModifiableContactPair layout" );
static_assert( sizeof( PxModifiableContact ) == 64 && sizeof( PxContactPatch ) == 48, "ModifiableContact layout" );
std::atomic<ua3_contact_modify_fn> s_contactModify{ nullptr };

class Modify : public PxContactModifyCallback, public PxCCDContactModifyCallback
{
public:
	uint32_t world = 0;
	void onContactModify( PxContactModifyPair* const pairs, PxU32 count ) override
	{
		ua3_contact_modify_fn cb = s_contactModify.load( std::memory_order_acquire );
		if ( cb != nullptr && count != 0 )
		{
			cb( world, pairs, count, 0 );
		}
	}
	void onCCDContactModify( PxContactModifyPair* const pairs, PxU32 count ) override
	{
		ua3_contact_modify_fn cb = s_contactModify.load( std::memory_order_acquire );
		if ( cb != nullptr && count != 0 )
		{
			cb( world, pairs, count, 1 );
		}
	}
};

class Filter : public PxSimulationFilterCallback
{
public:
	World* world = nullptr;
	PxFilterFlags pairFound( PxU32, PxFilterObjectAttributes, PxFilterData, const PxActor*, const PxShape* shape0,
							 PxFilterObjectAttributes, PxFilterData, const PxActor*, const PxShape* shape1,
							 PxPairFlags& ) override;
	void pairLost( PxU32, PxFilterObjectAttributes, PxFilterData, PxFilterObjectAttributes, PxFilterData, bool ) override {}
	bool statusChange( PxU32&, PxPairFlags&, PxFilterFlags& ) override
	{
		return false;
	}
};

struct ContactPairSlot
{
	PxShape* first;
	PxShape* second;
	uint32_t dataStart;
	uint32_t dataCount : 31;
	uint32_t touchFound : 1;
	uint32_t nextFirst;
	uint32_t nextSecond;
};

static std::atomic<uint64_t> g_nextContactEpoch{ 1 };

static uint64_t next_contact_epoch()
{
	uint64_t epoch = g_nextContactEpoch.fetch_add( 1, std::memory_order_relaxed );
	if ( epoch == 0 )
	{
		epoch = g_nextContactEpoch.fetch_add( 1, std::memory_order_relaxed );
	}
	return epoch;
}

struct World
{
	PxScene* scene = nullptr;
	Events events;
	std::vector<ua3_contact_header> contactHeaders;
	std::vector<ua3_contact_pair> contactPairs;
	std::vector<ua3_contact_point> contactPoints;
	Filter filter;
	Modify modify;
	std::vector<ua3_pair> lists[5]; // contact begin, contact end, sensor begin, sensor end, contact persist
	std::set<std::pair<PxShape*, PxShape*>> ignores;
	// Pooled per-step contact storage indexed by intrusive per-shape lists (reset in O(1) via contactEpoch).
	uint64_t contactEpoch = next_contact_epoch();
	std::vector<ContactPairSlot> contactPairSlots;
	std::vector<ua3_contact> contactPool;
	std::vector<PxContactPairPoint> extractScratch;
	std::vector<std::pair<uint64_t, float>> broken; // joints broken in the last step, with the force
	std::vector<struct Vehicle*> vehicles;
	std::vector<PxVehicleWheels*> vehicleScratch;
	std::vector<PxVehicleWheelQueryResult> vehicleQueryScratch;
	std::vector<PxArticulationReducedCoordinate*> articulations;
	PxBatchQuery* wheelQuery = nullptr;
	std::vector<PxRaycastQueryResult> wheelResults;
	std::vector<PxRaycastHit> wheelHits;
	PxControllerManager* controllers = nullptr; // created with the first character controller
	uint64_t controllerFilterRevision = 0;
	bool sleeping = true;
	bool deferIdleScene = false;
    bool deferredContactReports = false;
};

std::vector<World*> s_worlds;

World* world_of( uint32_t id )
{
	return id >= 1 && id <= s_worlds.size() ? s_worlds[id - 1] : nullptr;
}

World* world_of_actor( const PxActor* actor )
{
	PxScene* scene = actor != nullptr ? actor->getScene() : nullptr;
	return scene != nullptr ? static_cast<World*>( scene->userData ) : nullptr;
}

std::pair<PxShape*, PxShape*> ordered( PxShape* a, PxShape* b )
{
	return a < b ? std::make_pair( a, b ) : std::make_pair( b, a );
}

uint32_t find_contact_slot( const World* world, PxShape* first, PxShape* second )
{
	ShapeInfo* ia = info( first );
	ShapeInfo* ib = info( second );
	if ( ia == nullptr || ib == nullptr ||
		 ia->contactEpoch != world->contactEpoch || ib->contactEpoch != world->contactEpoch )
	{
		return UINT32_MAX;
	}
	const bool walkFirst = ia->contactPairCount <= ib->contactPairCount;
	uint32_t idx = walkFirst ? ia->contactHead : ib->contactHead;
	const auto& slots = world->contactPairSlots;
	while ( idx != UINT32_MAX )
	{
		const auto& slot = slots[idx];
		if ( slot.first == first && slot.second == second )
		{
			return idx;
		}
		idx = walkFirst ? slot.nextFirst : slot.nextSecond;
	}
	return UINT32_MAX;
}

void erase_contact_slot( World* world, PxShape* first, PxShape* second )
{
	const uint32_t idx = find_contact_slot( world, first, second );
	if ( idx != UINT32_MAX && !world->contactPairSlots[idx].touchFound )
	{
		world->contactPairSlots[idx].dataCount = 0;
	}
}

void set_contact_slot( World* world, PxShape* first, PxShape* second, uint32_t dataStart, uint32_t dataCount, bool touchFound )
{
	ShapeInfo* ia = info( first );
	ShapeInfo* ib = info( second );
	if ( ia == nullptr || ib == nullptr )
	{
		return;
	}
	const uint32_t existing = find_contact_slot( world, first, second );
	if ( existing != UINT32_MAX )
	{
		auto& slot = world->contactPairSlots[existing];
		slot.dataStart = dataStart;
		slot.dataCount = dataCount;
		slot.touchFound |= touchFound ? 1u : 0u;
		return;
	}
	const uint64_t epoch = world->contactEpoch;
	if ( ia->contactEpoch != epoch )
	{
		ia->contactEpoch = epoch;
		ia->contactHead = UINT32_MAX;
		ia->contactPairCount = 0;
	}
	if ( ib->contactEpoch != epoch )
	{
		ib->contactEpoch = epoch;
		ib->contactHead = UINT32_MAX;
		ib->contactPairCount = 0;
	}
	const uint32_t slotIdx = static_cast<uint32_t>( world->contactPairSlots.size() );
	ContactPairSlot slot;
	slot.first = first;
	slot.second = second;
	slot.dataStart = dataStart;
	slot.dataCount = dataCount;
	slot.touchFound = touchFound ? 1u : 0u;
	slot.nextFirst = ia->contactHead;
	ia->contactHead = slotIdx;
	++ia->contactPairCount;
	if ( first != second )
	{
		slot.nextSecond = ib->contactHead;
		ib->contactHead = slotIdx;
		++ib->contactPairCount;
	}
	else
	{
		slot.nextSecond = UINT32_MAX;
	}
	world->contactPairSlots.push_back( slot );
}

void Events::onContact( const PxContactPairHeader& header, const PxContactPair* pairs, PxU32 count )
{
	world->contactHeaders.push_back( { pack( header.actors[0] ), pack( header.actors[1] ),
		static_cast<uint32_t>( world->contactPairs.size() ), count, static_cast<uint16_t>( header.flags ) } );
	PxContactPairPoint stackPoints[64];
	for ( PxU32 i = 0; i < count; ++i )
	{
		const PxContactPair& pair = pairs[i];
		const bool removed = static_cast<bool>( pair.flags & ( PxContactPairFlag::eREMOVED_SHAPE_0 | PxContactPairFlag::eREMOVED_SHAPE_1 ) );
		ua3_contact_pair report = { pack( pair.shapes[0] ), pack( pair.shapes[1] ),
			static_cast<uint32_t>( world->contactPoints.size() ), 0,
			static_cast<uint16_t>( pair.flags ), static_cast<uint16_t>( pair.events ), PxVec3( 0 ) };
		PxContactPairPoint* pts = stackPoints;
		PxU32 n = 0;
		if ( !removed && pair.contactCount > 0 )
		{
			if ( pair.contactCount > 64 )
			{
				if ( world->extractScratch.size() < pair.contactCount )
				{
					world->extractScratch.resize( pair.contactCount );
				}
				pts = world->extractScratch.data();
			}
			n = pair.extractContacts( pts, pair.contactCount );
			report.count = n;
			for ( PxU32 j = 0; j < n; ++j )
			{
				const auto& p = pts[j];
				world->contactPoints.push_back( { p.position, p.separation, p.normal,
					p.internalFaceIndex0, p.impulse, p.internalFaceIndex1 } );
				report.impulseSum += p.impulse;
			}
		}
		world->contactPairs.push_back( report );
		if ( removed )
		{
			continue;
		}
		PxShape* a = pair.shapes[0];
		PxShape* b = pair.shapes[1];
		ShapeInfo* ia = info( a );
		ShapeInfo* ib = info( b );
		const uint64_t packedA = pack( a );
		const uint64_t packedB = pack( b );
		const bool reported = ( ( ia && ia->contactEvents ) || ( ib && ib->contactEvents ) );
		if ( reported )
		{
			if ( pair.events & PxPairFlag::eNOTIFY_TOUCH_FOUND )
			{
				world->lists[0].push_back( { packedA, packedB } );
			}
			if ( pair.events & PxPairFlag::eNOTIFY_TOUCH_LOST )
			{
				world->lists[1].push_back( { packedA, packedB } );
			}
			if ( pair.events & PxPairFlag::eNOTIFY_TOUCH_PERSISTS )
			{
				world->lists[4].push_back( { packedA, packedB } );
			}
		}
		PxShape* first = a < b ? a : b;
		PxShape* second = a < b ? b : a;
		const bool touchFound = static_cast<bool>( pair.events & PxPairFlag::eNOTIFY_TOUCH_FOUND );
		const bool touchLost = static_cast<bool>( pair.events & PxPairFlag::eNOTIFY_TOUCH_LOST );
		// Preserve contacts reported with TOUCH_FOUND even if TOUCH_LOST fires in the same
		// step so OnCollisionEnter still receives the step's contact manifold. TOUCH_LOST-only
		// steps still clear any non-enter slot so exited pairs report 0 contacts.
		if ( touchLost && !touchFound )
		{
			erase_contact_slot( world, first, second );
			continue;
		}
		if ( pair.contactCount == 0 )
		{
			continue;
		}
		if ( n == 0 )
		{
			erase_contact_slot( world, first, second );
			continue;
		}
		const uint32_t dataStart = static_cast<uint32_t>( world->contactPool.size() );
		world->contactPool.resize( dataStart + n );
		ua3_contact* dst = world->contactPool.data() + dataStart;
		for ( PxU32 p = 0; p < n; ++p )
		{
			// PhysX's normal points from the second shape to the first.
			dst[p].shapeA = packedA;
			dst[p].shapeB = packedB;
			dst[p].point = pts[p].position;
			dst[p].normal = -pts[p].normal;
			dst[p].separation = pts[p].separation;
			dst[p].normalImpulse = PxAbs( pts[p].impulse.dot( pts[p].normal ) );
			dst[p].impulse = pts[p].impulse;
		}
		set_contact_slot( world, first, second, dataStart, n, touchFound );
	}
}

void Events::onConstraintBreak( PxConstraintInfo* constraints, PxU32 count )
{
	for ( PxU32 i = 0; i < count; ++i )
	{
		if ( constraints[i].type != PxConstraintExtIDs::eJOINT )
		{
			continue;
		}
		PxJoint* joint = static_cast<PxJoint*>( constraints[i].externalReference );
		// The force is read once the step's results are in (ua3_world_broken_joints).
		world->broken.push_back( { pack( joint ), 0.0f } );
	}
}

void Events::onTrigger( PxTriggerPair* pairs, PxU32 count )
{
	for ( PxU32 i = 0; i < count; ++i )
	{
		const PxTriggerPair& pair = pairs[i];
		if ( pair.flags & ( PxTriggerPairFlag::eREMOVED_SHAPE_TRIGGER | PxTriggerPairFlag::eREMOVED_SHAPE_OTHER ) )
		{
			continue;
		}
		if ( pair.status & PxPairFlag::eNOTIFY_TOUCH_FOUND )
		{
			world->lists[2].push_back( { pack( pair.triggerShape ), pack( pair.otherShape ) } );
		}
		if ( pair.status & PxPairFlag::eNOTIFY_TOUCH_LOST )
		{
			world->lists[3].push_back( { pack( pair.triggerShape ), pack( pair.otherShape ) } );
		}
	}
}

PxFilterFlags Filter::pairFound( PxU32, PxFilterObjectAttributes, PxFilterData, const PxActor*, const PxShape* shape0,
								 PxFilterObjectAttributes, PxFilterData, const PxActor*, const PxShape* shape1, PxPairFlags& )
{
	if ( world->ignores.count( ordered( const_cast<PxShape*>( shape0 ), const_cast<PxShape*>( shape1 ) ) ) )
	{
		return PxFilterFlag::eSUPPRESS;
	}
	return PxFilterFlag::eDEFAULT;
}

// Continuous sweeps static colliders. ContinuousDynamic also sweeps dynamic and kinematic
// targets. Compat selects Discrete dynamic targets measured by physicsccdhinge in 6000.0.71f1;
// other releases retain their previous exclusion. Speculative CCD uses the body flag alone.
bool sweeps( bool moving, PxU32 flags, PxFilterObjectAttributes other, PxU32 otherFlags, bool discreteTargets )
{
	PxU32 mode = ( flags & FlagCcdMask ) >> FlagCcdShift, otherMode = ( otherFlags & FlagCcdMask ) >> FlagCcdShift;
	if ( !moving )
	{
		return false;
	}
	if ( PxGetFilterObjectType( other ) == PxFilterObjectType::eRIGID_STATIC )
	{
		return mode == CcdContinuous || mode == CcdContinuousDynamic;
	}
	// Kinematic colliders remain sweep targets even though their own mode can be Discrete.
    // Unity 6000.0.71f1: physicsccdhinge, thin kinematic wall controls for all three shapes.
	return mode == CcdContinuousDynamic &&
		( discreteTargets || PxFilterObjectIsKinematic( other ) || otherMode != CcdDiscrete || ( otherFlags & FlagCcdModeless ) );
}

// Layers collide as layers_meet decides, unless either side contacts nothing. Trigger pairs include
// trigger/trigger overlaps. The scene's kinematic pair filtering modes decide which non-dynamic
// pairs reach this shader. Those pairs generate contacts and reports, without solver response.
// A contact pair with a modifiable collider on either side goes to the contact modification
// callbacks (Collider.hasModifiableContacts, 6000.0 Scripting API; trigger pairs have no contacts).
PxFilterFlags shader( PxFilterObjectAttributes attributes0, PxFilterData data0, PxFilterObjectAttributes attributes1,
					  PxFilterData data1, PxPairFlags& pairFlags, const void* constantBlock, PxU32 constantBlockSize )
{
	if ( ( ( data0.word2 | data1.word2 ) & FlagNoContacts ) != 0 || !layers_meet( data0, data1, false ) )
	{
		return PxFilterFlag::eSUPPRESS;
	}
	bool trigger0 = PxFilterObjectIsTrigger( attributes0 ), trigger1 = PxFilterObjectIsTrigger( attributes1 );
	if ( trigger0 || trigger1 )
	{
		pairFlags = PxPairFlag::eTRIGGER_DEFAULT;
		return ( data0.word2 | data1.word2 ) & FlagIgnores ? PxFilterFlag::eCALLBACK : PxFilterFlag::eDEFAULT;
	}
	auto moving = []( PxFilterObjectAttributes attributes )
	{
		const auto type = PxGetFilterObjectType( attributes );
		return type == PxFilterObjectType::eARTICULATION ||
			( type == PxFilterObjectType::eRIGID_DYNAMIC && !PxFilterObjectIsKinematic( attributes ) );
	};
	bool moving0 = moving( attributes0 );
	bool moving1 = moving( attributes1 );
	pairFlags = PxPairFlag::eDETECT_DISCRETE_CONTACT | PxPairFlag::eNOTIFY_TOUCH_FOUND | PxPairFlag::eNOTIFY_TOUCH_LOST |
				PxPairFlag::eNOTIFY_TOUCH_PERSISTS;
	if ( ( data0.word2 | data1.word2 ) & FlagContactReports )
	{
		pairFlags |= PxPairFlag::eNOTIFY_CONTACT_POINTS;
	}
	if ( ( data0.word2 | data1.word2 ) & FlagModifiable )
	{
		pairFlags |= PxPairFlag::eMODIFY_CONTACTS;
	}
	if ( moving0 || moving1 )
	{
		pairFlags |= PxPairFlag::eSOLVE_CONTACT;
		bool discreteTargets = constantBlock != nullptr && constantBlockSize == sizeof( int ) && *static_cast<const int*>( constantBlock ) != 0;
		if ( sweeps( moving0, data0.word2, attributes1, data1.word2, discreteTargets ) ||
			 sweeps( moving1, data1.word2, attributes0, data0.word2, discreteTargets ) )
		{
			pairFlags |= PxPairFlag::eDETECT_CCD_CONTACT;
		}
	}
	return ( data0.word2 | data1.word2 ) & FlagIgnores ? PxFilterFlag::eCALLBACK : PxFilterFlag::eDEFAULT;
}

void scrub_shape_world( World* world, PxShape* shape )
{
	if ( world == nullptr || shape == nullptr )
	{
		return;
	}
	ShapeInfo* si = info( shape );
	if ( si != nullptr && si->ignores > 0 )
	{
		for ( auto it = world->ignores.begin(); it != world->ignores.end(); )
		{
			if ( it->first == shape || it->second == shape )
			{
				ShapeInfo* other = info( it->first == shape ? it->second : it->first );
				if ( other != nullptr && other->ignores > 0 )
				{
					--other->ignores;
				}
				it = world->ignores.erase( it );
			}
			else
			{
				++it;
			}
		}
		si->ignores = 0;
	}
	if ( si != nullptr && si->contactEpoch == world->contactEpoch )
	{
		uint32_t idx = si->contactHead;
		while ( idx != UINT32_MAX )
		{
			auto& slot = world->contactPairSlots[idx];
			slot.dataCount = 0;
			slot.touchFound = 0;
			idx = ( slot.first == shape ) ? slot.nextFirst : slot.nextSecond;
		}
		si->contactEpoch = 0;
		si->contactHead = UINT32_MAX;
		si->contactPairCount = 0;
	}
}

void forget_shape( World* world, PxShape* shape )
{
	scrub_shape_world( world, shape );
	delete info( shape );
	shape->userData = nullptr;
	s_shapes.erase( shape );
}

void refilter( PxShape* shape )
{
	PxRigidActor* actor = shape->getActor();
	if ( actor != nullptr && actor->getScene() != nullptr )
	{
		// Reevaluate the existing overlap, including trigger Exit/Enter when an
		// ignored pair changes. resetFiltering removes its broadphase volume.
		shape->setSimulationFilterData( shape->getSimulationFilterData() );
	}
}

// A shape not yet attached passes the body it is going to.
PxU32 filter_flags( const PxShape* shape, const PxRigidActor* actor )
{
	ShapeInfo* i = info( shape );
	return ( i->contactEvents ? FlagContactEvents : 0u ) | ( i->sensorEvents ? FlagSensorEvents : 0u ) | ( i->ignores > 0 ? FlagIgnores : 0u ) |
		   ( i->layers & LayerOverride ? FlagLayerOverride : 0u ) | ( i->layers & LayerNoContacts ? FlagNoContacts : 0u ) |
		   ( i->layers & LayerModifiable ? FlagModifiable : 0u ) |
		   ( i->layers & LayerContactReports ? FlagContactReports : 0u ) | ccd_bits( actor != nullptr ? actor : shape->getActor() );
}

void set_filter_flags( PxShape* shape, const PxRigidActor* actor = nullptr )
{
	PxFilterData data = shape->getSimulationFilterData();
	data.word2 = filter_flags( shape, actor );
	shape->setSimulationFilterData( data );
}

// ------------------------------------------------------------------------------------ vehicles

// Unity's tire: per axis a friction curve (a cubic Hermite from (0, 0) with the chord's slope up
// to the extremum with a zero tangent, another to the asymptote with zero tangents, then flat)
// times its stiffness and the filtered tire load, against the slip; the pair kept inside the
// ellipse of the two curves' extremum forces (measured: tests/projects/vehicles).
struct TireCurves
{
	float forward[5]; // extremum slip, extremum value, asymptote slip, asymptote value, stiffness
	float sideways[5];
};

PxF32 curve( const float* c, PxF32 slip )
{
	PxF32 a = PxAbs( slip );
	PxF32 exS = c[0], exV = c[1], asS = c[2], asV = c[3];
	if ( a <= exS )
	{
		if ( exS <= 0.0f )
		{
			return exV;
		}
		PxF32 t = a / exS, t2 = t * t, t3 = t2 * t;
		return ( t3 - 2.0f * t2 + t ) * exV + ( 3.0f * t2 - 2.0f * t3 ) * exV;
	}
	if ( a <= asS )
	{
		PxF32 t = ( a - exS ) / ( asS - exS ), t2 = t * t, t3 = t2 * t;
		return exV + ( asV - exV ) * ( 3.0f * t2 - 2.0f * t3 );
	}
	return asV;
}

PxF32 sign( PxF32 f )
{
	return f > 0.0f ? 1.0f : ( f < 0.0f ? -1.0f : 0.0f );
}

void unity_tire( const void* shaderData, const PxF32 friction, const PxF32 longSlipIn, const PxF32 latSlipIn, const PxF32 camber, const PxF32 omega,
				 const PxF32 radius, const PxF32 recipRadius, const PxF32 restLoad, const PxF32 normalisedLoad, const PxF32 load, const PxF32 gravity,
				 const PxF32 recipGravity, PxF32& wheelTorque, PxF32& longForce, PxF32& latForce, PxF32& alignMoment )
{
	PX_UNUSED( friction );
	PX_UNUSED( camber );
	PX_UNUSED( omega );
	PX_UNUSED( recipRadius );
	PX_UNUSED( restLoad );
	PX_UNUSED( normalisedLoad );
	PX_UNUSED( gravity );
	PX_UNUSED( recipGravity );
	const TireCurves& t = *static_cast<const TireCurves*>( shaderData );
	PxF32 longSlip = PxAbs( longSlipIn ) >= 1e-5f ? longSlipIn : 0.0f;
	PxF32 latSlip = PxAbs( latSlipIn ) >= 1e-5f ? latSlipIn : 0.0f;
	longForce = longSlip == 0.0f ? 0.0f : sign( longSlip ) * curve( t.forward, longSlip ) * t.forward[4] * load;
	latForce = latSlip == 0.0f ? 0.0f : -sign( latSlip ) * curve( t.sideways, latSlip ) * t.sideways[4] * load;
	PxF32 lf = t.forward[1] * t.forward[4] * load, ls = t.sideways[1] * t.sideways[4] * load;
	if ( lf > 0.0f && ls > 0.0f )
	{
		PxF32 e = ( longForce / lf ) * ( longForce / lf ) + ( latForce / ls ) * ( latForce / ls );
		if ( e > 1.0f )
		{
			PxF32 k = 1.0f / PxSqrt( e );
			longForce *= k;
			latForce *= k;
		}
	}
	wheelTorque = -longForce * radius;
	alignMoment = 0.0f;
}

// Wheel rays: the vehicle's layer mask against the shape's layer, never its own shapes nor triggers.
PxQueryHitType::Enum wheel_filter( PxFilterData query, PxFilterData object, const void*, PxU32, PxHitFlags& )
{
	if ( ( query.word0 & object.word0 ) == 0 || ( object.word3 & 1u ) != 0 )
	{
		return PxQueryHitType::eNONE;
	}
	if ( query.word1 == object.word1 && query.word2 == object.word2 )
	{
		return PxQueryHitType::eNONE;
	}
	return PxQueryHitType::eBLOCK;
}

struct Vehicle
{
	World* world = nullptr;
	PxRigidDynamic* actor = nullptr;
	PxVehicleNoDrive* drive = nullptr;
	PxU32 wheels = 0;
	std::vector<TireCurves> curves;
	std::vector<PxWheelQueryResult> results;
	bool simulated = false;
};

FlatPtrSet<Vehicle> s_vehicles;

Vehicle* vehicle_of( uint64_t id )
{
	Vehicle* v = reinterpret_cast<Vehicle*>( static_cast<uintptr_t>( id ) );
	return s_vehicles.count( v ) ? v : nullptr;
}

// One surface type, one tire type, friction 1: Unity's tires ignore the ground's material.
// Initialized eagerly in sdk_locked() so update_vehicles never mutates global state under shared_lock.
PxVehicleDrivableSurfaceToTireFrictionPairs* friction_pairs()
{
	return s_frictionPairs;
}

void update_vehicles( World* world, float dt )
{
	if ( world->vehicles.empty() )
	{
		return;
	}
	auto& vehicles = world->vehicleScratch;
	auto& queries = world->vehicleQueryScratch;
	vehicles.clear();
	queries.clear();
	PxU32 rays = 0;
	for ( Vehicle* v : world->vehicles )
	{
		if ( v->drive == nullptr || v->actor->getScene() == nullptr )
		{
			continue;
		}
		vehicles.push_back( v->drive );
		// A sleeping vehicle writes no results: the last ones stay (as Unity reports them).
		if ( v->results.size() != v->wheels )
		{
			v->results.assign( v->wheels, PxWheelQueryResult() );
		}
		PxVehicleWheelQueryResult q;
		q.wheelQueryResults = v->results.data();
		q.nbWheelQueryResults = v->wheels;
		queries.push_back( q );
		rays += v->drive->mWheelsSimData.getNbWheels4() * 4;
	}
	if ( vehicles.empty() )
	{
		return;
	}
	if ( world->wheelResults.size() < rays || world->wheelQuery == nullptr )
	{
		if ( world->wheelQuery != nullptr )
		{
			world->wheelQuery->release();
		}
		world->wheelResults.assign( rays, PxRaycastQueryResult() );
		world->wheelHits.assign( rays, PxRaycastHit() );
		PxBatchQueryDesc desc( rays, 0, 0 );
		desc.queryMemory.userRaycastResultBuffer = world->wheelResults.data();
		desc.queryMemory.userRaycastTouchBuffer = world->wheelHits.data();
		desc.queryMemory.raycastTouchBufferSize = rays;
		desc.preFilterShader = wheel_filter;
		world->wheelQuery = world->scene->createBatchQuery( desc );
	}
	PxVehicleSuspensionRaycasts( world->wheelQuery, static_cast<PxU32>( vehicles.size() ), vehicles.data(), static_cast<PxU32>( world->wheelResults.size() ),
								 world->wheelResults.data() );
	PxVehicleUpdates( dt, world->scene->getGravity(), *friction_pairs(), static_cast<PxU32>( vehicles.size() ), vehicles.data(), queries.data() );
	for ( Vehicle* v : world->vehicles )
	{
		if ( v->drive != nullptr && v->actor->getScene() != nullptr )
		{
			v->simulated = true;
		}
	}
}

void release_vehicle( Vehicle* v )
{
	if ( v->drive != nullptr )
	{
		v->drive->free();
		v->drive = nullptr;
	}
	if ( v->world != nullptr )
	{
		auto& list = v->world->vehicles;
		list.erase( std::remove( list.begin(), list.end(), v ), list.end() );
	}
	s_vehicles.erase( v );
	delete v;
}

// -------------------------------------------------------------------------- character controllers

// What a character controller's move touched, for OnControllerColliderHit.
struct ua3_cct_hit
{
	uint64_t shape;
	ua3_vec3 point;
	ua3_vec3 normal;
	ua3_vec3 direction;
	float length;
};

// A PxCapsuleController with its move's hits and filter: the shapes whose layers meet its own
// (layers_meet, in the query pre-filter), never shapes in an ignored pair with its own.
struct Character : public PxUserControllerHitReport, public PxQueryFilterCallback, public PxControllerFilterCallback
{
	World* world = nullptr;
	PxCapsuleController* controller = nullptr;
	PxShape* shape = nullptr; // its kinematic actor's
	uint64_t filterRevision = 0;
	std::vector<ua3_cct_hit> hits;

	void onShapeHit( const PxControllerShapeHit& hit ) override
	{
		add( hit, hit.shape );
	}
	void onControllerHit( const PxControllersHit& hit ) override;
	void onObstacleHit( const PxControllerObstacleHit& ) override {}

	void add( const PxControllerHit& hit, PxShape* touched )
	{
		ua3_cct_hit h;
		h.shape = pack( touched );
		h.point = PxVec3( static_cast<float>( hit.worldPos.x ), static_cast<float>( hit.worldPos.y ), static_cast<float>( hit.worldPos.z ) );
		h.normal = hit.worldNormal;
		h.direction = hit.dir;
		h.length = hit.length;
		hits.push_back( h );
	}

	bool ignores( const PxShape* other ) const
	{
		return !world->ignores.empty() && world->ignores.count( ordered( shape, const_cast<PxShape*>( other ) ) ) != 0;
	}

	// A move meets the shapes whose layers meet the controller's, whether or not either detects
	// collisions (detectCollisions keeps bodies and other controllers out, not the move itself).
	PxQueryHitType::Enum preFilter( const PxFilterData&, const PxShape* other, const PxRigidActor*, PxHitFlags& ) override
	{
		return ignores( other ) || !layers_meet( shape->getSimulationFilterData(), other->getSimulationFilterData(), true ) ? PxQueryHitType::eNONE : PxQueryHitType::eBLOCK;
	}
	PxQueryHitType::Enum postFilter( const PxFilterData&, const PxQueryHit& ) override
	{
		return PxQueryHitType::eBLOCK;
	}

	// Two controllers collide as their layers do, unless either does not detect collisions.
	bool filter( const PxController& a, const PxController& b ) override
	{
		const Character* ca = static_cast<const Character*>( a.getUserData() );
		const Character* cb = static_cast<const Character*>( b.getUserData() );
		if ( ca == nullptr || cb == nullptr )
		{
			return true;
		}
		PxFilterData da = ca->shape->getSimulationFilterData(), db = cb->shape->getSimulationFilterData();
		return ( ( da.word2 | db.word2 ) & FlagNoContacts ) == 0 && layers_meet( da, db, true ) && !ca->ignores( cb->shape );
	}
};

FlatPtrSet<Character> s_characters;

bool filter_changed( const PxFilterData& before, const PxFilterData& after )
{
    return before.word0 != after.word0 || before.word1 != after.word1 || before.word2 != after.word2 || before.word3 != after.word3;
}

// Filter changes are observed before each controller's next move. A revision coalesces
// changes to many shapes without walking every controller for each shape.
void invalidate_controllers( World* world )
{
    if ( world != nullptr ) ++world->controllerFilterRevision;
}

void Character::onControllerHit( const PxControllersHit& hit )
{
	const Character* other = static_cast<const Character*>( hit.other->getUserData() );
	if ( other != nullptr )
	{
		add( hit, other->shape );
	}
}

Character* character_of( uint64_t id )
{
	Character* c = reinterpret_cast<Character*>( static_cast<uintptr_t>( id ) );
	return s_characters.count( c ) ? c : nullptr;
}

void release_character( Character* c )
{
	if ( c->shape != nullptr )
	{
		forget_shape( c->world, c->shape );
	}
	if ( c->controller != nullptr )
	{
		c->controller->release();
	}
	s_characters.erase( c );
	delete c;
}

void release_controllers( World* world )
{
	std::vector<Character*> toRelease;
	s_characters.for_each( [world, &toRelease]( Character* c ) {
		if ( c->world == world )
		{
			toRelease.push_back( c );
		}
	} );
	for ( Character* c : toRelease )
	{
		release_character( c );
	}
	if ( world->controllers != nullptr )
	{
		world->controllers->release();
		world->controllers = nullptr;
	}
}
} // namespace

// ----------------------------------------------------------------------------------------- api

UA3_API int ua3_version()
{
	return UA3_VERSION;
}

// Unity's physics settings: default contact offset, sleep threshold, max depenetration velocity
// and angular speed, solver iterations (for bodies created after).
UA3_API void ua3_settings( float contactOffset, float sleepThreshold, float maxDepenetration, float maxAngularVelocity,
						   int positionIterations, int velocityIterations )
{
	StateUniqueGuard stateLock;
	if ( !stateLock ) return;
	s_contactOffset = contactOffset;
	s_sleepThreshold = sleepThreshold;
	s_maxDepenetration = maxDepenetration;
	s_maxAngularVelocity = maxAngularVelocity;
	s_positionIterations = positionIterations;
	s_velocityIterations = velocityIterations;
}

// ----------------------------------------------------------------------------------- world

UA3_API void ua3_set_improved_patch_friction( int enabled )
{
	StateUniqueGuard stateLock;
	if ( !stateLock ) return;
	improved_patch_friction_locked( enabled != 0 );
}

UA3_API uint32_t ua3_world_create( ua3_vec3 gravityIn, float restitutionThreshold, float hitEventThreshold, int enableSleep,
								const ua3_scene_def* settings )
{
	PxVec3 gravity = gravityIn;
	(void)hitEventThreshold;
	if ( settings == nullptr || settings->solverType < 0 || settings->solverType > 1 ||
		settings->frictionType < 0 || settings->frictionType > 2 || settings->contactPairsMode < 0 || settings->contactPairsMode > 3 )
	{
		std::fprintf( stderr, "Unbound: invalid DynamicsManager solver type, friction type or contact pairs mode\n" );
		return 0;
	}
	StateUniqueGuard stateLock;
	if ( !stateLock ) return 0;
	if ( !sdk_locked() )
	{
		return 0;
	}
	improved_patch_friction_locked( settings->improvedPatchFriction != 0 );
	World* world = new World();
	world->events.world = world;
	world->filter.world = world;
	world->sleeping = enableSleep != 0;
	world->deferIdleScene = settings->deferIdleScene != 0;
	PxSceneDesc desc( s_physics->getTolerancesScale() );
	desc.gravity = gravity;
	desc.cpuDispatcher = s_dispatcher;
	desc.filterShader = shader;
	desc.filterShaderData = &settings->ccdDiscreteDynamicTargets;
	desc.filterShaderDataSize = sizeof( settings->ccdDiscreteDynamicTargets );
	desc.filterCallback = &world->filter;
	desc.simulationEventCallback = &world->events;
	desc.contactModifyCallback = &world->modify;
	desc.ccdContactModifyCallback = &world->modify;
	desc.bounceThresholdVelocity = restitutionThreshold;
	desc.frictionType = static_cast<PxFrictionType::Enum>( settings->frictionType );
	desc.solverType = static_cast<PxSolverType::Enum>( settings->solverType );
	desc.broadPhaseType = PxBroadPhaseType::eSAP;
	desc.flags |= PxSceneFlag::eENABLE_CCD | PxSceneFlag::eREQUIRE_RW_LOCK;
	if ( !settings->enablePcm ) desc.flags &= ~PxSceneFlag::eENABLE_PCM;
	if ( settings->enableEnhancedDeterminism ) desc.flags |= PxSceneFlag::eENABLE_ENHANCED_DETERMINISM;
	desc.staticKineFilteringMode = settings->contactPairsMode & 2 ? PxPairFilteringMode::eKEEP : PxPairFilteringMode::eSUPPRESS;
	desc.kineKineFilteringMode = settings->contactPairsMode & 1 ? PxPairFilteringMode::eKEEP : PxPairFilteringMode::eSUPPRESS;
	world->scene = s_physics->createScene( desc );
	if ( world->scene == nullptr )
	{
		delete world;
		return 0;
	}
	world->scene->userData = world;
	for ( size_t i = 0; i < s_worlds.size(); ++i )
	{
		if ( s_worlds[i] == nullptr )
		{
			s_worlds[i] = world;
			world->modify.world = static_cast<uint32_t>( i + 1 );
			return world->modify.world;
		}
	}
	s_worlds.push_back( world );
	world->modify.world = static_cast<uint32_t>( s_worlds.size() );
	return world->modify.world;
}

// The managed receiver of contact modification pairs (none: pairs pass unmodified).
UA3_API void ua3_set_contact_modify_callback( ua3_contact_modify_fn callback )
{
	s_contactModify.store( callback, std::memory_order_release );
}

// The velocities of a pair's actor during contact modification (ModifiableContactPair.bodyVelocity):
// a static actor's are zero.
UA3_API void ua3_actor_velocity( const PxRigidActor* actor, ua3_vec3* linear, ua3_vec3* angular )
{
	const PxRigidBody* body = actor != nullptr ? actor->is<PxRigidBody>() : nullptr;
	if ( linear != nullptr ) *linear = ua3_vec3( body != nullptr ? body->getLinearVelocity() : PxVec3( 0.0f ) );
	if ( angular != nullptr ) *angular = ua3_vec3( body != nullptr ? body->getAngularVelocity() : PxVec3( 0.0f ) );
}

static void release_articulation( World* world, PxArticulationReducedCoordinate* tree )
{
	std::vector<PxArticulationLink*> links( tree->getNbLinks() );
	tree->getLinks( links.data(), static_cast<PxU32>( links.size() ) );
	for ( PxArticulationLink* link : links )
	{
		std::vector<PxShape*> shapes( link->getNbShapes() );
		link->getShapes( shapes.data(), static_cast<PxU32>( shapes.size() ) );
		for ( PxShape* shape : shapes )
		{
			forget_shape( world, shape );
		}
		s_bodies.erase( link );
	}
	if ( auto* cache = static_cast<PxArticulationCache*>( tree->userData ) )
	{
		tree->releaseCache( *cache );
		tree->userData = nullptr;
	}
	tree->release();
}

UA3_API void ua3_world_destroy( uint32_t id )
{
	StateUniqueGuard stateLock;
	if ( !stateLock ) return;
	World* world = world_of( id );
	if ( world == nullptr )
	{
		return;
	}
	{
		SceneWriteGuard sceneLock( world->scene );
		while ( !world->vehicles.empty() )
		{
			release_vehicle( world->vehicles.back() );
		}
		release_controllers( world );
		for ( auto* tree : world->articulations )
		{
			release_articulation( world, tree );
		}
		if ( world->wheelQuery != nullptr )
		{
			world->wheelQuery->release();
			world->wheelQuery = nullptr;
		}
		s_joints.erase_if( [world]( PxJoint* joint, PxScene* scene ) {
			if ( scene == world->scene )
			{
				joint->release();
				return true;
			}
			return false;
		} );
		PxU32 count = world->scene->getNbActors( PxActorTypeFlag::eRIGID_STATIC | PxActorTypeFlag::eRIGID_DYNAMIC );
		std::vector<PxActor*> actors( count );
		world->scene->getActors( PxActorTypeFlag::eRIGID_STATIC | PxActorTypeFlag::eRIGID_DYNAMIC, actors.data(), count );
		std::vector<PxShape*> shapes;
		for ( PxActor* actor : actors )
		{
			PxRigidActor* rigid = actor->is<PxRigidActor>();
			if ( rigid == nullptr )
			{
				continue;
			}
			const PxU32 nbShapes = rigid->getNbShapes();
			if ( nbShapes > 0 )
			{
				shapes.resize( nbShapes );
				rigid->getShapes( shapes.data(), nbShapes );
				for ( PxU32 i = 0; i < nbShapes; ++i )
				{
					forget_shape( nullptr, shapes[i] );
				}
			}
			s_bodies.erase( rigid );
			rigid->release();
		}
	}
	// Release the scene after unlocking SceneWriteGuard: NpScene::release() acquires lockWrite()
	// internally and destroys its RW lock before returning.
	world->scene->release();
	s_worlds[id - 1] = nullptr;
	delete world;
	// Clean up cached materials once no live worlds or shapes remain.
	bool anyWorldAlive = false;
	for ( World* w : s_worlds )
	{
		if ( w != nullptr )
		{
			anyWorldAlive = true;
			break;
		}
	}
	if ( !anyWorldAlive && s_shapes.empty() )
	{
		release_materials_locked();
	}
}

UA3_API void ua3_world_step( uint32_t id, float timeStep, int subStepCount )
{
	(void)subStepCount;
	StateSharedGuard stateLock;
	World* world = world_of( id );
	if ( world == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( world->scene );
	for ( auto& list : world->lists )
	{
		list.clear();
	}
	world->contactEpoch = next_contact_epoch();
	world->contactPairSlots.clear();
	world->contactPool.clear();
	if ( world->extractScratch.capacity() > 4096 )
	{
		std::vector<PxContactPairPoint>().swap( world->extractScratch );
	}
    if ( !world->deferredContactReports )
    {
        world->contactHeaders.clear();
        world->contactPairs.clear();
        world->contactPoints.clear();
    }
    // Unity retains removal reports while there is no rigid body in the scene.
    // Preserve the actual SDK reports and append the next fetched batch in order.
    world->deferredContactReports = world->articulations.empty() &&
        world->scene->getNbActors( PxActorTypeFlag::eRIGID_DYNAMIC ) == 0;
	world->broken.clear();
	if ( world->deferIdleScene && world->articulations.empty() && world->scene->getNbActors(
		PxActorTypeFlag::eRIGID_STATIC | PxActorTypeFlag::eRIGID_DYNAMIC ) == 0 ) return;
	update_vehicles( world, timeStep );
	world->scene->simulate( timeStep );
	world->scene->fetchResults( true );
}

UA3_API void ua3_world_set_gravity( uint32_t id, ua3_vec3 gravityIn )
{
	PxVec3 gravity = gravityIn;
	StateSharedGuard stateLock;
	if ( World* world = world_of( id ) )
	{
		SceneWriteGuard sceneLock( world->scene );
		world->scene->setGravity( gravity );
	}
}

UA3_API void ua3_world_set_restitution_threshold( uint32_t id, float value )
{
	StateSharedGuard stateLock;
	if ( World* world = world_of( id ) )
	{
		SceneWriteGuard sceneLock( world->scene );
		world->scene->setBounceThresholdVelocity( value );
	}
}

UA3_API void ua3_world_enable_sleeping( uint32_t id, int flag )
{
	StateSharedGuard stateLock;
	if ( World* world = world_of( id ) )
	{
		SceneWriteGuard sceneLock( world->scene );
		world->sleeping = flag != 0;
	}
}

// The begin/end events of the last step: kind 0 contact begin, 1 contact end, 2 sensor begin
// (a = sensor), 3 sensor end. Returns the number of events; at most capacity are written.
UA3_API int ua3_world_events( uint32_t id, int kind, ua3_pair* out, int capacity )
{
	StateSharedGuard stateLock;
	World* world = world_of( id );
	if ( world == nullptr || kind < 0 || kind > 4 )
	{
		return 0;
	}
	SceneReadGuard sceneLock( world->scene );
	const std::vector<ua3_pair>& list = world->lists[kind];
	const int count = static_cast<int>( list.size() );
	const int toCopy = count < capacity ? count : capacity;
	if ( out != nullptr && toCopy > 0 )
	{
		std::memcpy( out, list.data(), static_cast<size_t>( toCopy ) * sizeof( ua3_pair ) );
	}
	return count;
}

// Borrowed until the next simulation or world destruction. Managed code gives the
// public arrays a safety handle valid only through contact and legacy callbacks.
UA3_API const ua3_contact_header* ua3_world_contact_headers( uint32_t id, int* count )
{
    StateSharedGuard stateLock;
    World* world = world_of( id );
    if ( world == nullptr )
    {
        if ( count != nullptr ) *count = 0;
        return nullptr;
    }
    SceneReadGuard sceneLock( world->scene );
    int n = !world->deferredContactReports ? static_cast<int>( world->contactHeaders.size() ) : 0;
    if ( count != nullptr ) *count = n;
    return n ? world->contactHeaders.data() : nullptr;
}
UA3_API const ua3_contact_pair* ua3_world_contact_pairs( uint32_t id )
{
    StateSharedGuard stateLock;
    World* world = world_of( id );
    if ( world == nullptr ) return nullptr;
    SceneReadGuard sceneLock( world->scene );
    return world->contactPairs.data();
}
UA3_API const ua3_contact_point* ua3_world_contact_points( uint32_t id )
{
    StateSharedGuard stateLock;
    World* world = world_of( id );
    if ( world == nullptr ) return nullptr;
    SceneReadGuard sceneLock( world->scene );
    return world->contactPoints.data();
}

// Public contact face indices refer to the authored triangle order. Non-mesh
// colliders (including height fields) have no public mesh triangle index.
uint32_t mesh_triangle_index( const PxShape* shape, uint32_t index )
{
    if ( !shape || index == UINT32_MAX || shape->getGeometryType() != PxGeometryType::eTRIANGLEMESH )
        return UINT32_MAX;
    PxTriangleMeshGeometry geometry;
    if ( !shape->getTriangleMeshGeometry( geometry ) || index >= geometry.triangleMesh->getNbTriangles() )
        return UINT32_MAX;
    const PxU32* remap = geometry.triangleMesh->getTrianglesRemap();
    return remap ? remap[index] : index;
}

UA3_API uint32_t ua3_shape_contact_face_index( uint64_t id, uint32_t index )
{
    StateSharedGuard stateLock;
    PxShape* shape = shape_of( id );
    if ( shape == nullptr ) return UINT32_MAX;
    SceneReadGuard sceneLock( scene_of_shape( shape ) );
    return mesh_triangle_index( shape, index );
}

// Physics.IgnoreCollision between two shapes.
UA3_API void ua3_ignore_pair( uint32_t id, uint64_t a, uint64_t b, int ignore )
{
	StateSharedGuard stateLock;
	World* world = world_of( id );
	PxShape* sa = shape_of( a );
	PxShape* sb = shape_of( b );
	if ( world == nullptr || sa == nullptr || sb == nullptr ||
		 scene_of_shape( sa ) != world->scene || scene_of_shape( sb ) != world->scene )
	{
		return;
	}
	SceneWriteGuard sceneLock( world->scene );
	auto key = ordered( sa, sb );
	bool present = world->ignores.count( key ) != 0;
	if ( ( ignore != 0 ) == present )
	{
		return;
	}
	if ( ignore )
	{
		world->ignores.insert( key );
		++info( sa )->ignores;
		++info( sb )->ignores;
	}
	else
	{
		world->ignores.erase( key );
		--info( sa )->ignores;
		--info( sb )->ignores;
	}
	set_filter_flags( sa );
	set_filter_flags( sb );
	refilter( sa );
	refilter( sb );
	invalidate_controllers( world );
}

// ------------------------------------------------------------------------------------ bodies

// Motion lock bits: 1 linear x, 2 linear y, 4 linear z, 8 angular x, 16 angular y, 32 angular z
// (PhysX's PxRigidDynamicLockFlag bits).
struct ua3_body_def
{
	int type; // 0 static, 1 kinematic, 2 dynamic
	PxVec3 position;
	PxQuat rotation;
	PxVec3 linearVelocity;
	PxVec3 angularVelocity;
	float linearDamping;
	float angularDamping;
	float gravityScale;
	int locks;
	int enableSleep;
	int isAwake;
	int isBullet;
};

struct ua3_articulation_drive_def
{
	float lowerLimit;
	float upperLimit;
	float stiffness;
	float damping;
	float forceLimit;
	float target;
	float targetVelocity;
	int32_t driveType;
};
static_assert( sizeof( ua3_articulation_drive_def ) == 32, "articulation drive ABI" );

struct ua3_articulation_link_def
{
	ua3_vec3 position;
	ua3_quat rotation;
	ua3_vec3 childAnchorPosition;
	ua3_quat childAnchorRotation;
	ua3_vec3 parentAnchorPosition;
	ua3_quat parentAnchorRotation;
	float mass;
	float linearDamping;
	float angularDamping;
	float jointFriction;
	int32_t parent;
	int32_t jointType;
	int32_t useGravity;
	uint32_t motions; // two bits per PxArticulationAxis
	ua3_articulation_drive_def drives[3];
	float maxJointVelocity;
	float maxLinearVelocity;
	float maxAngularVelocity;
	float maxDepenetrationVelocity;
	uint32_t limitOverrides; // bit 0: maxLinearVelocity, bit 1: maxAngularVelocity, bit 2: maxDepenetrationVelocity
	int32_t collisionDetectionMode;
};
static_assert( sizeof( ua3_articulation_link_def ) == 236, "articulation link ABI" );

static float articulation_deg_to_rad( float degrees )
{
	const float turns = degrees / 360.0f;
	return ( turns + turns ) * 3.14159274f;
}

static void apply_articulation_joint_drives( PxArticulationJointReducedCoordinate* joint, int32_t jointType,
											 uint32_t motions, const ua3_articulation_drive_def drives[3],
											 float maxJointVelocity )
{
	if ( std::isfinite( maxJointVelocity ) )
	{
		joint->setMaxJointVelocity( maxJointVelocity );
	}
	int axisCount = 0;
	PxArticulationAxis::Enum axes[3]{};
	bool isAngular = false;
	if ( jointType == PxArticulationJointType::eREVOLUTE )
	{
		axisCount = 1;
		axes[0] = PxArticulationAxis::eTWIST;
		isAngular = true;
	}
	else if ( jointType == PxArticulationJointType::eSPHERICAL )
	{
		axisCount = 3;
		axes[0] = PxArticulationAxis::eTWIST;
		axes[1] = PxArticulationAxis::eSWING1;
		axes[2] = PxArticulationAxis::eSWING2;
		isAngular = true;
	}
	else if ( jointType == PxArticulationJointType::ePRISMATIC )
	{
		axisCount = 3;
		axes[0] = PxArticulationAxis::eX;
		axes[1] = PxArticulationAxis::eY;
		axes[2] = PxArticulationAxis::eZ;
		isAngular = false;
	}
	for ( int i = 0; i < axisCount; ++i )
	{
		const PxArticulationAxis::Enum axis = axes[i];
		const ua3_articulation_drive_def& d = drives[i];
		const unsigned motion = ( motions >> ( static_cast<unsigned>( axis ) * 2 ) ) & 3u;
		if ( motion == PxArticulationMotion::eLIMITED )
		{
			float low = isAngular ? articulation_deg_to_rad( d.lowerLimit ) : d.lowerLimit;
			float high = isAngular ? articulation_deg_to_rad( d.upperLimit ) : d.upperLimit;
			if ( low > high ) low = high;
			joint->setLimit( axis, low, high );
		}
		PxArticulationDriveType::Enum pxType = PxArticulationDriveType::eNONE;
		float stiffness = d.stiffness;
		float damping = d.damping;
		switch ( d.driveType )
		{
			case 0: pxType = PxArticulationDriveType::eFORCE; break;
			case 1: pxType = PxArticulationDriveType::eACCELERATION; break;
			case 2: pxType = PxArticulationDriveType::eTARGET; stiffness = 1.0f; break;
			case 3: pxType = PxArticulationDriveType::eVELOCITY; damping = 1.0f; break;
			default: pxType = PxArticulationDriveType::eNONE; break;
		}
		joint->setDrive( axis, stiffness, damping, d.forceLimit, pxType );
		const float target = isAngular ? articulation_deg_to_rad( d.target ) : d.target;
		const float targetVel = isAngular ? articulation_deg_to_rad( d.targetVelocity ) : -d.targetVelocity;
		joint->setDriveTarget( axis, target );
		joint->setDriveVelocity( axis, targetVel );
	}
}

static uint32_t articulation_joint_dof_count( PxArticulationLink* link )
{
	auto* joint = link != nullptr ? static_cast<PxArticulationJointReducedCoordinate*>( link->getInboundJoint() ) : nullptr;
	if ( joint == nullptr ) return 0;
	switch ( joint->getJointType() )
	{
		case PxArticulationJointType::eREVOLUTE:
		case PxArticulationJointType::ePRISMATIC:
			return 1;
		case PxArticulationJointType::eSPHERICAL:
		{
			uint32_t unlocked = 0;
			if ( joint->getMotion( PxArticulationAxis::eTWIST ) != PxArticulationMotion::eLOCKED ) unlocked++;
			if ( joint->getMotion( PxArticulationAxis::eSWING1 ) != PxArticulationMotion::eLOCKED ) unlocked++;
			if ( joint->getMotion( PxArticulationAxis::eSWING2 ) != PxArticulationMotion::eLOCKED ) unlocked++;
			return unlocked == 1 ? 1u : 3u;
		}
		default:
			return 0;
	}
}

static bool articulation_link_dof_slice( PxArticulationReducedCoordinate& tree, PxArticulationLink* target,
										 uint32_t& outOffset, uint32_t& outCount )
{
	outOffset = 0;
	outCount = articulation_joint_dof_count( target );
	if ( outCount == 0 || outCount > 3 )
	{
		outCount = 0;
		return false;
	}
	constexpr uint32_t maxLinks = 64;
	const uint32_t nbLinks = tree.getNbLinks();
	if ( nbLinks == 0 || nbLinks > maxLinks )
	{
		outCount = 0;
		return false;
	}
	PxArticulationLink* links[maxLinks]{};
	tree.getLinks( links, nbLinks );
	uint32_t dofsByIndex[maxLinks]{};
	for ( uint32_t i = 0; i < nbLinks; ++i )
	{
		const uint32_t idx = links[i]->getLinkIndex();
		if ( idx < maxLinks ) dofsByIndex[idx] = articulation_joint_dof_count( links[i] );
	}
	const uint32_t targetIndex = target->getLinkIndex();
	for ( uint32_t i = 0; i < targetIndex && i < maxLinks; ++i )
	{
		outOffset += dofsByIndex[i];
	}
	return true;
}

static PxReal* articulation_cache_channel( PxArticulationCache& cache, uint32_t cacheFlag )
{
	switch ( cacheFlag )
	{
		case PxArticulationCache::eVELOCITY: return cache.jointVelocity;
		case PxArticulationCache::eACCELERATION: return cache.jointAcceleration;
		case PxArticulationCache::ePOSITION: return cache.jointPosition;
		case PxArticulationCache::eFORCE: return cache.jointForce;
		case PxArticulationCache::eDRIVEFORCE: return cache.jointDriveForce;
		default: return nullptr;
	}
}

UA3_API uint64_t ua3_articulation_create( uint32_t id, const ua3_articulation_link_def* definitions,
										uint32_t count, int fixedBase, uint32_t positionIterations,
										uint32_t velocityIterations, float sleepThreshold, uint64_t* handles )
{
	// PhysX reduced-coordinate trees support up to 64 links, including the root.
	constexpr uint32_t maxLinks = 64;
	StateUniqueGuard stateLock;
	if ( !stateLock ) return 0;
	World* world = world_of( id );
	if ( world == nullptr || count == 0 || count > maxLinks )
	{
		return 0;
	}
	SceneWriteGuard sceneLock( world->scene );
	auto* tree = s_physics->createArticulationReducedCoordinate();
	if ( tree == nullptr )
	{
		return 0;
	}
	tree->setArticulationFlag( PxArticulationFlag::eFIX_BASE, fixedBase != 0 );
	tree->setArticulationFlag( PxArticulationFlag::eDRIVE_LIMITS_ARE_FORCES, true );
	tree->setSolverIterationCounts( positionIterations, velocityIterations );
	tree->setSleepThreshold( sleepThreshold );
	PxArticulationLink* links[maxLinks]{};
	for ( uint32_t i = 0; i < count; ++i )
	{
		const auto& def = definitions[i];
		if ( ( i != 0 && ( def.parent < 0 || static_cast<uint32_t>( def.parent ) >= i ) ) ||
			 def.jointType < PxArticulationJointType::eFIX || def.jointType > PxArticulationJointType::eSPHERICAL )
		{
			tree->release();
			return 0;
		}
		PxArticulationLink* parent = i == 0 ? nullptr : links[def.parent];
		auto* link = tree->createLink( parent, PxTransform( def.position, def.rotation ) );
		if ( link == nullptr )
		{
			tree->release();
			return 0;
		}
		links[i] = link;
		link->setMass( def.mass );
		link->setLinearDamping( def.linearDamping );
		link->setAngularDamping( def.angularDamping );
		link->setActorFlag( PxActorFlag::eDISABLE_GRAVITY, def.useGravity == 0 );
		if ( ( def.limitOverrides & 1u ) != 0 ) link->setMaxLinearVelocity( def.maxLinearVelocity );
		link->setMaxAngularVelocity( def.maxAngularVelocity );
		link->setMaxDepenetrationVelocity( def.maxDepenetrationVelocity );
		apply_ccd( link, ccd_mode_of( def.collisionDetectionMode ) );
		if ( parent == nullptr )
		{
			continue;
		}
		auto* joint = static_cast<PxArticulationJointReducedCoordinate*>( link->getInboundJoint() );
		joint->setParentPose( PxTransform( def.parentAnchorPosition, def.parentAnchorRotation ) );
		joint->setChildPose( PxTransform( def.childAnchorPosition, def.childAnchorRotation ) );
		joint->setJointType( static_cast<PxArticulationJointType::Enum>( def.jointType ) );
		joint->setFrictionCoefficient( def.jointFriction );
		for ( unsigned axis = 0; axis < PxArticulationAxis::eCOUNT; ++axis )
		{
			unsigned motion = ( def.motions >> ( axis * 2 ) ) & 3;
			if ( motion != PxArticulationMotion::eLOCKED )
			{
				joint->setMotion( static_cast<PxArticulationAxis::Enum>( axis ),
								  static_cast<PxArticulationMotion::Enum>( motion ) );
			}
		}
		apply_articulation_joint_drives( joint, def.jointType, def.motions, def.drives, def.maxJointVelocity );
	}
	world->scene->addArticulation( *tree );
	if ( tree->getScene() != world->scene )
	{
		tree->release();
		return 0;
	}
	world->articulations.push_back( tree );
	for ( uint32_t i = 0; i < count; ++i )
	{
		s_bodies.insert( links[i] );
		handles[i] = pack( links[i] );
	}
	return pack( tree );
}

UA3_API void ua3_articulation_destroy( uint32_t id, uint64_t handle )
{
	StateUniqueGuard stateLock;
	if ( !stateLock ) return;
	World* world = world_of( id );
	if ( world == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( world->scene );
	auto* tree = reinterpret_cast<PxArticulationReducedCoordinate*>( static_cast<uintptr_t>( handle ) );
	auto found = std::find( world->articulations.begin(), world->articulations.end(), tree );
	if ( found != world->articulations.end() )
	{
		world->articulations.erase( found );
		release_articulation( world, tree );
	}
}

static PxArticulationLink* articulation_link_of( uint64_t handle )
{
	auto* actor = body_of( handle );
	return actor != nullptr ? actor->is<PxArticulationLink>() : nullptr;
}

static bool articulation_link_has_mass_shape( PxArticulationLink* link )
{
	const PxU32 total = link->getNbShapes();
	PxShape* buf[8];
	bool hasMass = false;
	for ( PxU32 offset = 0; offset < total; )
	{
		const PxU32 n = link->getShapes( buf, 8, offset );
		if ( n == 0 ) break;
		for ( PxU32 i = 0; i < n; ++i )
		{
			if ( !( buf[i]->getFlags() & PxShapeFlag::eSIMULATION_SHAPE ) )
				continue;
			switch ( buf[i]->getGeometryType() )
			{
				case PxGeometryType::eSPHERE:
				case PxGeometryType::eBOX:
				case PxGeometryType::eCAPSULE:
				case PxGeometryType::eCONVEXMESH:
					hasMass = true;
					break;
				default:
					return false;
			}
		}
		offset += n;
	}
	return hasMass;
}

UA3_API void ua3_articulation_set_mass( uint64_t handle, float mass )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return;
	SceneWriteGuard sceneLock( link->getScene() );
	link->setMass( mass );
}

UA3_API void ua3_articulation_recompute_mass( uint64_t handle, float mass, int explicitCom, int explicitTensor,
	ua3_vec3 centerOfMass, ua3_vec3 inertiaTensor, ua3_quat inertiaRotation )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return;
	SceneWriteGuard sceneLock( link->getScene() );
	link->setMass( mass );
	if ( explicitCom != 0 && explicitTensor != 0 )
	{
		link->setCMassLocalPose( PxTransform( centerOfMass, inertiaRotation ) );
		link->setMassSpaceInertiaTensor( inertiaTensor );
		return;
	}
	if ( articulation_link_has_mass_shape( link ) )
	{
		const PxVec3 com = centerOfMass;
		if ( PxRigidBodyExt::setMassAndUpdateInertia( *link, mass, explicitCom != 0 ? &com : nullptr, false ) )
		{
			if ( explicitTensor != 0 )
			{
				PxTransform cmass = link->getCMassLocalPose();
				cmass.q = inertiaRotation;
				link->setCMassLocalPose( cmass );
				link->setMassSpaceInertiaTensor( inertiaTensor );
			}
			return;
		}
		link->setMass( mass );
	}
	PxTransform cmass = link->getCMassLocalPose();
	cmass.p = explicitCom != 0 ? PxVec3( centerOfMass ) : PxVec3( 0.0f );
	if ( explicitTensor != 0 )
	{
		cmass.q = inertiaRotation;
		link->setMassSpaceInertiaTensor( inertiaTensor );
	}
	else
	{
		cmass.q = PxQuat( PxIdentity );
		link->setMassSpaceInertiaTensor( PxVec3( 1.0f, 1.0f, 1.0f ) );
	}
	link->setCMassLocalPose( cmass );
}

UA3_API void ua3_articulation_set_center_of_mass( uint64_t handle, ua3_vec3 centerOfMass )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return;
	SceneWriteGuard sceneLock( link->getScene() );
	PxTransform cmass = link->getCMassLocalPose();
	cmass.p = centerOfMass;
	link->setCMassLocalPose( cmass );
}

UA3_API void ua3_articulation_set_inertia_tensor( uint64_t handle, ua3_vec3 inertiaTensor )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return;
	SceneWriteGuard sceneLock( link->getScene() );
	link->setMassSpaceInertiaTensor( inertiaTensor );
}

UA3_API void ua3_articulation_set_inertia_rotation( uint64_t handle, ua3_quat inertiaRotation )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return;
	SceneWriteGuard sceneLock( link->getScene() );
	PxTransform cmass = link->getCMassLocalPose();
	cmass.q = inertiaRotation;
	link->setCMassLocalPose( cmass );
}

UA3_API int ua3_articulation_get_mass_properties( uint64_t handle, ua3_vec3* centerOfMass,
	ua3_vec3* worldCenterOfMass, ua3_vec3* inertiaTensor, ua3_quat* inertiaRotation )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return 0;
	SceneReadGuard sceneLock( link->getScene() );
	const PxTransform cmass = link->getCMassLocalPose();
	if ( centerOfMass != nullptr ) *centerOfMass = ua3_vec3( cmass.p );
	if ( worldCenterOfMass != nullptr ) *worldCenterOfMass = ua3_vec3( link->getGlobalPose().transform( cmass.p ) );
	if ( inertiaTensor != nullptr ) *inertiaTensor = ua3_vec3( link->getMassSpaceInertiaTensor() );
	if ( inertiaRotation != nullptr )
	{
		inertiaRotation->x = cmass.q.x;
		inertiaRotation->y = cmass.q.y;
		inertiaRotation->z = cmass.q.z;
		inertiaRotation->w = cmass.q.w;
	}
	return 1;
}

UA3_API int ua3_articulation_get_world_inertia_matrix( uint64_t handle, float* outMat3x3 )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr || outMat3x3 == nullptr ) return 0;
	SceneReadGuard sceneLock( link->getScene() );
	const PxTransform cmass = link->getCMassLocalPose();
	const PxMat33 rot( link->getGlobalPose().q * cmass.q );
	const PxVec3 diag = link->getMassSpaceInertiaTensor();
	const PxMat33 scaled( rot.column0 * diag.x, rot.column1 * diag.y, rot.column2 * diag.z );
	const PxMat33 world = scaled * rot.getTranspose();
	outMat3x3[0] = world.column0.x; outMat3x3[1] = world.column0.y; outMat3x3[2] = world.column0.z;
	outMat3x3[3] = world.column1.x; outMat3x3[4] = world.column1.y; outMat3x3[5] = world.column1.z;
	outMat3x3[6] = world.column2.x; outMat3x3[7] = world.column2.y; outMat3x3[8] = world.column2.z;
	return 1;
}

UA3_API void ua3_articulation_link_settings( uint64_t handle, float linearDamping, float angularDamping,
	float jointFriction, int useGravity, int positionIterations, int velocityIterations, int fixedBase )
{
	StateSharedGuard stateLock;
	auto* actor = body_of( handle );
	auto* link = actor != nullptr ? actor->is<PxArticulationLink>() : nullptr;
	if ( link == nullptr ) return;
	SceneWriteGuard sceneLock( link->getScene() );
	link->setLinearDamping( linearDamping );
	link->setAngularDamping( angularDamping );
	link->setActorFlag( PxActorFlag::eDISABLE_GRAVITY, useGravity == 0 );
	if ( auto* joint = link->getInboundJoint() )
		static_cast<PxArticulationJointReducedCoordinate*>( joint )->setFrictionCoefficient( jointFriction );
	if ( positionIterations > 0 )
	{
		auto& tree = static_cast<PxArticulationReducedCoordinate&>( link->getArticulation() );
		tree.setSolverIterationCounts( static_cast<uint32_t>( positionIterations ), static_cast<uint32_t>( velocityIterations ) );
		const bool fixed = fixedBase != 0;
		if ( tree.getArticulationFlags().isSet( PxArticulationFlag::eFIX_BASE ) != fixed )
			tree.setArticulationFlag( PxArticulationFlag::eFIX_BASE, fixed );
	}
}

UA3_API void ua3_articulation_joint_frames( uint64_t handle, ua3_vec3 parentPosition,
	ua3_quat parentRotation, ua3_vec3 childPosition, ua3_quat childRotation )
{
	StateSharedGuard stateLock;
	auto* actor = body_of( handle );
	auto* link = actor != nullptr ? actor->is<PxArticulationLink>() : nullptr;
	if ( link == nullptr ) return;
	SceneWriteGuard sceneLock( link->getScene() );
	if ( auto* joint = static_cast<PxArticulationJointReducedCoordinate*>( link->getInboundJoint() ) )
	{
		joint->setParentPose( PxTransform( parentPosition, parentRotation ) );
		joint->setChildPose( PxTransform( childPosition, childRotation ) );
	}
}

static void invalidate_articulation_cache( PxArticulationReducedCoordinate& tree )
{
	if ( auto* cache = static_cast<PxArticulationCache*>( tree.userData ) )
	{
		tree.releaseCache( *cache );
		tree.userData = nullptr;
	}
}

UA3_API void ua3_articulation_joint_configure( uint64_t handle, int32_t jointType, uint32_t motions,
	const ua3_articulation_drive_def* drives, float maxJointVelocity, float jointFriction )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr || drives == nullptr ) return;
	if ( jointType < PxArticulationJointType::eFIX || jointType > PxArticulationJointType::eSPHERICAL ) return;
	SceneWriteGuard sceneLock( link->getScene() );
	auto* joint = static_cast<PxArticulationJointReducedCoordinate*>( link->getInboundJoint() );
	if ( joint == nullptr ) return;
	auto& tree = static_cast<PxArticulationReducedCoordinate&>( link->getArticulation() );

	joint->setFrictionCoefficient( jointFriction );
	joint->setJointType( static_cast<PxArticulationJointType::Enum>( jointType ) );
	for ( unsigned axis = 0; axis < PxArticulationAxis::eCOUNT; ++axis )
	{
		joint->setMotion( static_cast<PxArticulationAxis::Enum>( axis ), PxArticulationMotion::eLOCKED );
	}
	for ( unsigned axis = 0; axis < PxArticulationAxis::eCOUNT; ++axis )
	{
		const unsigned motion = ( motions >> ( axis * 2 ) ) & 3u;
		if ( motion == PxArticulationMotion::eLIMITED || motion == PxArticulationMotion::eFREE )
		{
			joint->setMotion( static_cast<PxArticulationAxis::Enum>( axis ),
							  static_cast<PxArticulationMotion::Enum>( motion ) );
		}
	}
	apply_articulation_joint_drives( joint, jointType, motions, drives, maxJointVelocity );
	invalidate_articulation_cache( tree );
	if ( tree.getScene() != nullptr )
	{
		tree.commonInit();
		tree.wakeUp();
	}
}

UA3_API void ua3_articulation_joint_drives( uint64_t handle, int32_t jointType, uint32_t motions,
	const ua3_articulation_drive_def* drives, float maxJointVelocity )
{
	StateSharedGuard stateLock;
	auto* actor = body_of( handle );
	auto* link = actor != nullptr ? actor->is<PxArticulationLink>() : nullptr;
	if ( link == nullptr || drives == nullptr ) return;
	SceneWriteGuard sceneLock( link->getScene() );
	if ( auto* joint = static_cast<PxArticulationJointReducedCoordinate*>( link->getInboundJoint() ) )
	{
		apply_articulation_joint_drives( joint, jointType, motions, drives, maxJointVelocity );
		auto& tree = static_cast<PxArticulationReducedCoordinate&>( link->getArticulation() );
		if ( tree.getScene() != nullptr ) tree.wakeUp();
	}
}

UA3_API float ua3_articulation_get_max_joint_velocity( uint64_t handle )
{
	StateSharedGuard stateLock;
	auto* actor = body_of( handle );
	auto* link = actor != nullptr ? actor->is<PxArticulationLink>() : nullptr;
	if ( link == nullptr ) return 0.0f;
	SceneReadGuard sceneLock( link->getScene() );
	if ( auto* joint = static_cast<PxArticulationJointReducedCoordinate*>( link->getInboundJoint() ) )
	{
		return joint->getMaxJointVelocity();
	}
	return 0.0f;
}

static PxArticulationCache* articulation_cache( PxArticulationReducedCoordinate& tree )
{
	auto* cache = static_cast<PxArticulationCache*>( tree.userData );
	if ( cache == nullptr )
	{
		cache = tree.createCache();
		tree.userData = cache;
	}
	return cache;
}

UA3_API int32_t ua3_articulation_get_joint_dofs( uint64_t handle, uint32_t cacheFlag, float* outValues )
{
	if ( outValues == nullptr ) return 0;
	StateSharedGuard stateLock;
	auto* actor = body_of( handle );
	auto* link = actor != nullptr ? actor->is<PxArticulationLink>() : nullptr;
	if ( link == nullptr ) return 0;
	SceneWriteGuard sceneLock( link->getScene() );
	if ( link->getInboundJoint() == nullptr ) return 0;
	auto& tree = static_cast<PxArticulationReducedCoordinate&>( link->getArticulation() );
	if ( tree.getScene() == nullptr ) return 0;
	uint32_t offset = 0, count = 0;
	if ( !articulation_link_dof_slice( tree, link, offset, count ) ) return 0;
	PxArticulationCache* cache = articulation_cache( tree );
	if ( cache == nullptr ) return 0;
	tree.copyInternalStateToCache( *cache, PxArticulationCacheFlags( static_cast<PxU8>( cacheFlag ) ) );
	PxReal* channel = articulation_cache_channel( *cache, cacheFlag );
	if ( channel != nullptr )
	{
		for ( uint32_t i = 0; i < count; ++i ) outValues[i] = channel[offset + i];
	}
	else
	{
		count = 0;
	}
	return static_cast<int32_t>( count );
}

UA3_API void ua3_articulation_set_joint_dofs( uint64_t handle, uint32_t cacheFlag, const float* values, int32_t count )
{
	if ( values == nullptr || count <= 0 ) return;
	StateSharedGuard stateLock;
	auto* actor = body_of( handle );
	auto* link = actor != nullptr ? actor->is<PxArticulationLink>() : nullptr;
	if ( link == nullptr ) return;
	SceneWriteGuard sceneLock( link->getScene() );
	if ( link->getInboundJoint() == nullptr ) return;
	auto& tree = static_cast<PxArticulationReducedCoordinate&>( link->getArticulation() );
	if ( tree.getScene() == nullptr ) return;
	uint32_t offset = 0, linkCount = 0;
	if ( !articulation_link_dof_slice( tree, link, offset, linkCount ) || linkCount != static_cast<uint32_t>( count ) )
	{
		return;
	}
	PxArticulationCache* cache = articulation_cache( tree );
	if ( cache == nullptr ) return;
	const PxArticulationCacheFlags flags( static_cast<PxU8>( cacheFlag ) );
	tree.copyInternalStateToCache( *cache, flags );
	PxReal* channel = articulation_cache_channel( *cache, cacheFlag );
	if ( channel != nullptr )
	{
		for ( uint32_t i = 0; i < linkCount; ++i ) channel[offset + i] = values[i];
		tree.applyCache( *cache, flags, true );
	}
}

UA3_API int32_t ua3_articulation_get_tree_cache( uint64_t handle, uint32_t cacheFlag, float* outValues, int32_t capacity )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return -1;
	SceneWriteGuard sceneLock( link->getScene() );
	auto& tree = static_cast<PxArticulationReducedCoordinate&>( link->getArticulation() );
	if ( tree.getScene() == nullptr ) return -1;
	const bool fixedBase = tree.getArticulationFlags().isSet( PxArticulationFlag::eFIX_BASE );
	const uint32_t rootDofs = fixedBase ? 0u : 6u;
	const uint32_t jointDofs = tree.getDofs();
	const uint32_t total = rootDofs + jointDofs;
	if ( outValues != nullptr && capacity >= static_cast<int32_t>( total ) )
	{
		for ( uint32_t i = 0; i < rootDofs; ++i ) outValues[i] = 0.0f;
		if ( jointDofs > 0 )
		{
			PxArticulationCache* cache = articulation_cache( tree );
			if ( cache == nullptr ) return -1;
			tree.copyInternalStateToCache( *cache, PxArticulationCacheFlags( static_cast<PxU8>( cacheFlag ) ) );
			PxReal* channel = articulation_cache_channel( *cache, cacheFlag );
			if ( channel != nullptr )
				for ( uint32_t i = 0; i < jointDofs; ++i ) outValues[rootDofs + i] = channel[i];
			else
				for ( uint32_t i = 0; i < jointDofs; ++i ) outValues[rootDofs + i] = 0.0f;
		}
	}
	return static_cast<int32_t>( total );
}

UA3_API int32_t ua3_articulation_set_tree_cache( uint64_t handle, uint32_t cacheFlag, const float* values, int32_t count, int32_t* outExpectedSize )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return -1;
	SceneWriteGuard sceneLock( link->getScene() );
	auto& tree = static_cast<PxArticulationReducedCoordinate&>( link->getArticulation() );
	if ( tree.getScene() == nullptr ) return -1;
	const bool fixedBase = tree.getArticulationFlags().isSet( PxArticulationFlag::eFIX_BASE );
	const uint32_t rootDofs = fixedBase ? 0u : 6u;
	const uint32_t jointDofs = tree.getDofs();
	const int32_t total = static_cast<int32_t>( rootDofs + jointDofs );
	if ( outExpectedSize != nullptr ) *outExpectedSize = total;
	if ( count != total || ( count > 0 && values == nullptr ) ) return 0;
	if ( jointDofs > 0 )
	{
		for ( uint32_t i = 0; i < jointDofs; ++i )
			if ( !PxIsFinite( values[rootDofs + i] ) ) return 1;
		PxArticulationCache* cache = articulation_cache( tree );
		if ( cache == nullptr ) return -1;
		const PxArticulationCacheFlags flags( static_cast<PxU8>( cacheFlag ) );
		PxReal* channel = articulation_cache_channel( *cache, cacheFlag );
		if ( channel != nullptr )
		{
			for ( uint32_t i = 0; i < jointDofs; ++i ) channel[i] = values[rootDofs + i];
			tree.applyCache( *cache, flags, true );
		}
	}
	return 1;
}

UA3_API ua3_vec3 ua3_articulation_get_linear_velocity( uint64_t handle )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return ua3_vec3( PxVec3( 0.0f ) );
	SceneReadGuard sceneLock( link->getScene() );
	return ua3_vec3( link->getLinearVelocity() );
}

UA3_API void ua3_articulation_set_linear_velocity( uint64_t handle, ua3_vec3 velocity )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return;
	PxScene* scene = link->getScene();
	if ( scene == nullptr ) return;
	SceneWriteGuard sceneLock( scene );
	link->setLinearVelocity( velocity, true );
}

UA3_API ua3_vec3 ua3_articulation_get_angular_velocity( uint64_t handle )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return ua3_vec3( PxVec3( 0.0f ) );
	SceneReadGuard sceneLock( link->getScene() );
	return ua3_vec3( link->getAngularVelocity() );
}

UA3_API void ua3_articulation_set_angular_velocity( uint64_t handle, ua3_vec3 velocity )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return;
	PxScene* scene = link->getScene();
	if ( scene == nullptr ) return;
	SceneWriteGuard sceneLock( scene );
	link->setAngularVelocity( velocity, true );
}

UA3_API ua3_vec3 ua3_articulation_get_point_velocity( uint64_t handle, ua3_vec3 point, int local )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return ua3_vec3( PxVec3( 0.0f ) );
	SceneReadGuard sceneLock( link->getScene() );
	return local != 0
		? ua3_vec3( PxRigidBodyExt::getLocalVelocityAtLocalPos( *link, point ) )
		: ua3_vec3( PxRigidBodyExt::getVelocityAtPos( *link, point ) );
}

static PxForceMode::Enum articulation_force_mode( int mode )
{
	switch ( mode )
	{
		case 1: return PxForceMode::eIMPULSE;
		case 2: return PxForceMode::eVELOCITY_CHANGE;
		case 5: return PxForceMode::eACCELERATION;
		default: return PxForceMode::eFORCE;
	}
}

UA3_API void ua3_articulation_add_force( uint64_t handle, ua3_vec3 forceIn, int mode, int relative,
	int hasPosition, ua3_vec3 positionIn )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return;
	PxScene* scene = link->getScene();
	if ( scene == nullptr ) return;
	SceneWriteGuard sceneLock( scene );

	PxVec3 force = forceIn;
	if ( relative != 0 ) force = link->getGlobalPose().q.rotate( force );

	const PxForceMode::Enum pxMode = articulation_force_mode( mode );
	link->addForce( force, pxMode, true );
	if ( hasPosition != 0 )
	{
		const PxTransform pose = link->getGlobalPose();
		const PxVec3 worldCom = pose.transform( link->getCMassLocalPose().p );
		const PxVec3 torque = ( PxVec3( positionIn ) - worldCom ).cross( force );
		link->addTorque( torque, pxMode, true );
	}
}

UA3_API void ua3_articulation_add_torque( uint64_t handle, ua3_vec3 torqueIn, int mode, int relative )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return;
	PxScene* scene = link->getScene();
	if ( scene == nullptr ) return;
	SceneWriteGuard sceneLock( scene );

	PxVec3 torque = torqueIn;
	if ( relative != 0 ) torque = link->getGlobalPose().q.rotate( torque );

	link->addTorque( torque, articulation_force_mode( mode ), true );
}

static void articulation_accumulated_force_torque( const PxArticulationLink& link, float step,
	PxVec3& outForce, PxVec3& outTorque )
{
	PxVec3 linPerSec, linPerStep, angPerSec, angPerStep;
	link.getAccumulatedVelocityMods( linPerSec, linPerStep, angPerSec, angPerStep );
	const float invStep = 1.0f / step;
	outForce = ( linPerSec + linPerStep * invStep ) * link.getMass();
	const PxVec3 totalAngAccel = angPerSec + angPerStep * invStep;
	const PxQuat worldFrame = link.getGlobalPose().q * link.getCMassLocalPose().q;
	const PxVec3 local = worldFrame.rotateInv( totalAngAccel );
	const PxVec3 inertia = link.getMassSpaceInertiaTensor();
	outTorque = worldFrame.rotate( PxVec3( local.x * inertia.x, local.y * inertia.y, local.z * inertia.z ) );
}

UA3_API ua3_vec3 ua3_articulation_get_accumulated_force( uint64_t handle, float step )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return ua3_vec3( PxVec3( 0.0f ) );
	PxScene* scene = link->getScene();
	if ( scene == nullptr ) return ua3_vec3( PxVec3( 0.0f ) );
	SceneReadGuard sceneLock( scene );
	PxVec3 force, torque;
	articulation_accumulated_force_torque( *link, step, force, torque );
	return ua3_vec3( force );
}

UA3_API ua3_vec3 ua3_articulation_get_accumulated_torque( uint64_t handle, float step )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return ua3_vec3( PxVec3( 0.0f ) );
	PxScene* scene = link->getScene();
	if ( scene == nullptr ) return ua3_vec3( PxVec3( 0.0f ) );
	SceneReadGuard sceneLock( scene );
	PxVec3 force, torque;
	articulation_accumulated_force_torque( *link, step, force, torque );
	return ua3_vec3( torque );
}

UA3_API int32_t ua3_articulation_get_dense_jacobian( uint64_t handle, int32_t* outRows, int32_t* outCols,
	float* outValues, int32_t capacity )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return -1;
	SceneWriteGuard sceneLock( link->getScene() );
	auto& tree = static_cast<PxArticulationReducedCoordinate&>( link->getArticulation() );
	if ( tree.getScene() == nullptr ) return -1;
	const bool fixedBase = tree.getArticulationFlags().isSet( PxArticulationFlag::eFIX_BASE );
	const uint32_t rootDofs = fixedBase ? 0u : 6u;
	const uint32_t linkCount = tree.getNbLinks();
	const uint32_t jointCount = linkCount > 0 ? linkCount - 1u : 0u;
	uint32_t rows = rootDofs + jointCount * 6u;
	uint32_t cols = rootDofs + tree.getDofs();
	const int32_t count = static_cast<int32_t>( rows * cols );
	if ( outValues != nullptr && capacity >= count && count > 0 )
	{
		PxArticulationCache* cache = articulation_cache( tree );
		if ( cache == nullptr ) return -1;
		std::memset( cache->denseJacobian, 0, sizeof( float ) * static_cast<size_t>( count ) );
		PxU32 computedRows = 0, computedCols = 0;
		tree.computeDenseJacobian( *cache, computedRows, computedCols );
		rows = computedRows;
		cols = computedCols;
		const int32_t actual = static_cast<int32_t>( rows * cols );
		if ( actual <= capacity && actual > 0 )
			std::memcpy( outValues, cache->denseJacobian, sizeof( float ) * static_cast<size_t>( actual ) );
		if ( outRows != nullptr ) *outRows = static_cast<int32_t>( rows );
		if ( outCols != nullptr ) *outCols = static_cast<int32_t>( cols );
		return actual;
	}
	if ( outRows != nullptr ) *outRows = static_cast<int32_t>( rows );
	if ( outCols != nullptr ) *outCols = static_cast<int32_t>( cols );
	return count;
}

UA3_API int32_t ua3_articulation_get_tree_inverse_dynamics( uint64_t handle, int32_t mode, float step,
	float* outValues, int32_t capacity )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return -1;
	SceneWriteGuard sceneLock( link->getScene() );
	auto& tree = static_cast<PxArticulationReducedCoordinate&>( link->getArticulation() );
	if ( tree.getScene() == nullptr ) return -1;
	const bool fixedBase = tree.getArticulationFlags().isSet( PxArticulationFlag::eFIX_BASE );
	const uint32_t rootDofs = fixedBase ? 0u : 6u;
	const uint32_t jointDofs = tree.getDofs();
	const uint32_t total = rootDofs + jointDofs;
	if ( outValues != nullptr && capacity >= static_cast<int32_t>( total ) )
	{
		for ( uint32_t i = 0; i < rootDofs; ++i ) outValues[i] = 0.0f;
		if ( jointDofs > 0 )
		{
			tree.commonInit();
			PxArticulationCache* cache = articulation_cache( tree );
			if ( cache == nullptr ) return -1;
			if ( mode == 0 )
			{
				tree.copyInternalStateToCache( *cache, PxArticulationCache::ePOSITION );
				tree.computeGeneralizedGravityForce( *cache );
			}
			else if ( mode == 1 )
			{
				tree.copyInternalStateToCache( *cache, PxArticulationCache::eVELOCITY );
				tree.computeCoriolisAndCentrifugalForce( *cache );
			}
			else if ( mode == 2 )
			{
				const PxU32 nbLinks = tree.getNbLinks();
				PxArticulationLink* stackLinks[64];
				std::vector<PxArticulationLink*> heapLinks;
				PxArticulationLink** links = stackLinks;
				if ( nbLinks > 64 )
				{
					heapLinks.resize( nbLinks, nullptr );
					links = heapLinks.data();
				}
				tree.getLinks( links, nbLinks );
				for ( PxU32 i = 0; i < nbLinks; ++i )
				{
					PxArticulationLink* l = links[i];
					if ( l == nullptr ) continue;
					PxVec3 f( 0.0f ), t( 0.0f );
					articulation_accumulated_force_torque( *l, step, f, t );
					const PxU32 idx = l->getLinkIndex();
					if ( idx < nbLinks )
					{
						cache->externalForces[idx].force = f;
						cache->externalForces[idx].torque = t;
					}
				}
				tree.computeGeneralizedExternalForce( *cache );
			}
			for ( uint32_t i = 0; i < jointDofs; ++i ) outValues[rootDofs + i] = cache->jointForce[i];
		}
	}
	return static_cast<int32_t>( total );
}

UA3_API ua3_vec3 ua3_articulation_get_closest_point( uint64_t handle, ua3_vec3 linkPos, ua3_quat linkRot,
	ua3_vec3 targetIn )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	const PxVec3 target = targetIn;
	if ( link == nullptr || !target.isFinite() ) return targetIn;
	PxQuat rot = linkRot;
	if ( !PxVec3( linkPos ).isFinite() || !rot.isFinite() ) return targetIn;
	rot = safe_normalized_quat( rot );
	const PxTransform linkPose( linkPos, rot );
	SceneReadGuard sceneLock( link->getScene() );

	const PxU32 nbShapes = link->getNbShapes();
	if ( nbShapes == 0 )
		return ua3_vec3( linkPose.transform( link->getCMassLocalPose().p ) );

	PxVec3 bestPoint = linkPose.transform( link->getCMassLocalPose().p );
	PxReal bestDistSq = PX_MAX_F32;
	bool found = false;
	PxShape* shapes[8];
	PxU32 offset = 0;
	while ( offset < nbShapes )
	{
		const PxU32 got = link->getShapes( shapes, 8, offset );
		if ( got == 0 ) break;
		offset += got;
		for ( PxU32 i = 0; i < got; ++i )
		{
			PxShape* shape = shapes[i];
			if ( shape == nullptr ) continue;
			const PxGeometryHolder geometry = shape->getGeometry();
			const PxGeometryType::Enum type = geometry.getType();
			if ( type != PxGeometryType::eSPHERE && type != PxGeometryType::eCAPSULE &&
				 type != PxGeometryType::eBOX && type != PxGeometryType::eCONVEXMESH )
				continue;
			const PxTransform shapeWorld = linkPose * shape->getLocalPose();
			PxVec3 closest;
			const PxReal distSq = PxGeometryQuery::pointDistance( target, geometry.any(), shapeWorld, &closest );
			if ( distSq < bestDistSq )
			{
				bestDistSq = distSq;
				bestPoint = distSq > 0.0f ? closest : target;
				found = true;
			}
		}
	}
	return ua3_vec3( found ? bestPoint : linkPose.transform( link->getCMassLocalPose().p ) );
}

UA3_API void ua3_articulation_teleport_root( uint64_t handle, ua3_vec3 position, ua3_quat rotation )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return;
	SceneWriteGuard sceneLock( link->getScene() );
	if ( link->getInboundJoint() != nullptr ) return;
	auto& tree = static_cast<PxArticulationReducedCoordinate&>( link->getArticulation() );
	if ( tree.getScene() == nullptr ) return;
	PxVec3 p = position;
	PxQuat q = rotation;
	if ( !p.isFinite() || !q.isFinite() ) return;
	q = safe_normalized_quat( q );
	tree.teleportRootLink( PxTransform( p, q ), true );
}

UA3_API void ua3_articulation_set_awake( uint64_t handle, int awake )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return;
	SceneWriteGuard sceneLock( link->getScene() );
	auto& tree = static_cast<PxArticulationReducedCoordinate&>( link->getArticulation() );
	if ( tree.getScene() == nullptr ) return;
	if ( awake != 0 ) tree.wakeUp();
	else tree.putToSleep();
}

UA3_API int ua3_articulation_is_sleeping( uint64_t handle )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return 0;
	SceneReadGuard sceneLock( link->getScene() );
	auto& tree = static_cast<PxArticulationReducedCoordinate&>( link->getArticulation() );
	if ( tree.getScene() == nullptr ) return 0;
	return tree.isSleeping() ? 1 : 0;
}

UA3_API int ua3_articulation_get_limits( uint64_t handle, float* maxLinear, float* maxAngular,
	float* maxDepenetration, float* sleepThreshold )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return 0;
	SceneReadGuard sceneLock( link->getScene() );
	auto& tree = static_cast<PxArticulationReducedCoordinate&>( link->getArticulation() );
	if ( maxLinear != nullptr ) *maxLinear = link->getMaxLinearVelocity();
	if ( maxAngular != nullptr ) *maxAngular = link->getMaxAngularVelocity();
	if ( maxDepenetration != nullptr ) *maxDepenetration = link->getMaxDepenetrationVelocity();
	if ( sleepThreshold != nullptr ) *sleepThreshold = tree.getSleepThreshold();
	return 1;
}

UA3_API void ua3_articulation_set_limit( uint64_t handle, int kind, float value )
{
	StateSharedGuard stateLock;
	auto* link = articulation_link_of( handle );
	if ( link == nullptr ) return;
	SceneWriteGuard sceneLock( link->getScene() );
	auto& tree = static_cast<PxArticulationReducedCoordinate&>( link->getArticulation() );
	switch ( kind )
	{
		case 0: link->setMaxLinearVelocity( value ); break;
		case 1: link->setMaxAngularVelocity( value ); break;
		case 2: link->setMaxDepenetrationVelocity( value ); break;
		case 3: tree.setSleepThreshold( value ); break;
		default: break;
	}
}

UA3_API uint64_t ua3_body_create( uint32_t id, const ua3_body_def* def )
{
	if ( def == nullptr ) return 0;
	StateUniqueGuard stateLock;
	if ( !stateLock ) return 0;
	World* world = world_of( id );
	if ( world == nullptr )
	{
		return 0;
	}
	SceneWriteGuard sceneLock( world->scene );
	PxTransform pose( def->position, safe_normalized_quat( def->rotation ) );
	PxRigidActor* actor;
	if ( def->type == 0 )
	{
		actor = s_physics->createRigidStatic( pose );
	}
	else
	{
		PxRigidDynamic* body = s_physics->createRigidDynamic( pose );
		if ( body == nullptr )
		{
			return 0;
		}
		body->setRigidBodyFlag( PxRigidBodyFlag::eKINEMATIC, def->type == 1 );
		body->setLinearDamping( def->linearDamping );
		body->setAngularDamping( def->angularDamping );
		body->setActorFlag( PxActorFlag::eDISABLE_GRAVITY, def->gravityScale == 0.0f );
		body->setRigidDynamicLockFlags( PxRigidDynamicLockFlags( static_cast<PxU8>( def->locks & 63 ) ) );
		body->setSolverIterationCounts( static_cast<PxU32>( s_positionIterations ), static_cast<PxU32>( s_velocityIterations ) );
		body->setSleepThreshold( def->enableSleep && world->sleeping ? s_sleepThreshold : 0.0f );
		body->setMaxDepenetrationVelocity( s_maxDepenetration );
		body->setMaxAngularVelocity( s_maxAngularVelocity );
		apply_ccd( body, ccd_mode_of( def->isBullet ) );
		if ( def->type == 2 )
		{
			body->setLinearVelocity( def->linearVelocity, false );
			body->setAngularVelocity( def->angularVelocity, false );
		}
		actor = body;
	}
	if ( actor == nullptr )
	{
		return 0;
	}
	world->scene->addActor( *actor );
	if ( PxRigidDynamic* body = actor->is<PxRigidDynamic>() )
	{
		if ( !def->isAwake && def->type == 2 )
		{
			body->putToSleep();
		}
	}
	s_bodies.insert( actor );
	return pack( actor );
}

UA3_API void ua3_body_destroy( uint64_t id )
{
	StateUniqueGuard stateLock;
	if ( !stateLock ) return;
	PxRigidActor* actor = body_of( id );
	if ( actor == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( actor->getScene() );
	World* world = world_of_actor( actor );
	if ( world != nullptr && !world->vehicles.empty() )
	{
		size_t i = world->vehicles.size();
		while ( i > 0 )
		{
			--i;
			if ( i < world->vehicles.size() && world->vehicles[i]->actor == actor )
			{
				release_vehicle( world->vehicles[i] );
			}
		}
	}
	const PxU32 nbShapes = actor->getNbShapes();
	if ( nbShapes > 0 )
	{
		PxShape* stackShapes[16];
		std::vector<PxShape*> heapShapes;
		PxShape** shapesPtr = stackShapes;
		if ( nbShapes > 16 )
		{
			heapShapes.resize( nbShapes );
			shapesPtr = heapShapes.data();
		}
		actor->getShapes( shapesPtr, nbShapes );
		for ( PxU32 i = 0; i < nbShapes; ++i )
		{
			forget_shape( world, shapesPtr[i] );
		}
	}
	s_bodies.erase( actor );
	actor->release();
}

UA3_API int ua3_body_is_valid( uint64_t id )
{
	StateSharedGuard stateLock;
	return body_of( id ) != nullptr;
}

UA3_API void ua3_body_set_type( uint64_t id, int type )
{
	StateSharedGuard stateLock;
	if ( PxRigidDynamic* body = dynamic_of( id ) )
	{
		SceneWriteGuard sceneLock( body->getScene() );
		bool kinematic = type == 1;
		// PhysX ignores sweep CCD on a kinematic body and warns when the switch finds it set: drop it
		// first, then re-apply the body's own mode (apply_ccd restores sweep CCD for a dynamic body).
		if ( kinematic )
		{
			body->setRigidBodyFlag( PxRigidBodyFlag::eENABLE_CCD, false );
		}
		body->setRigidBodyFlag( PxRigidBodyFlag::eKINEMATIC, kinematic );
		apply_ccd( body, static_cast<PxU32>( reinterpret_cast<uintptr_t>( body->userData ) ) & 3u );
	}
}

UA3_API void ua3_body_get_transform( uint64_t id, PxVec3* position, PxQuat* rotation )
{
	StateSharedGuard stateLock;
	PxRigidActor* actor = body_of( id );
	PxTransform pose( PxIdentity );
	if ( actor != nullptr )
	{
		SceneReadGuard sceneLock( actor->getScene() );
		pose = actor->getGlobalPose();
	}
	*position = pose.p;
	*rotation = pose.q;
}

UA3_API void ua3_body_set_transform( uint64_t id, ua3_vec3 positionIn, ua3_quat rotationIn )
{
	PxVec3 position = positionIn;
	PxQuat rotation = rotationIn;
	StateSharedGuard stateLock;
	if ( PxRigidActor* actor = body_of( id ) )
	{
		SceneWriteGuard sceneLock( actor->getScene() );
		actor->setGlobalPose( PxTransform( position, safe_normalized_quat( rotation ) ) );
	}
}

// Batch transform sync entry referencing a pinned TransformHierarchyHeader SoA slab directly.
// flags: bit 0 = setGlobalPose, bit 1 = setKinematicTarget.
struct ua3_soa_body_sync
{
	uint64_t actor;
	const float* world_pos;
	const float* world_rot;
	int32_t slot;
	int32_t flags;
};
static_assert( sizeof( ua3_soa_body_sync ) == 32, "ua3_soa_body_sync is 32 bytes" );

UA3_API void ua3_bodies_set_transforms_soa( const ua3_soa_body_sync* entries, int count )
{
	if ( entries == nullptr || count <= 0 ) return;
	StateSharedGuard stateLock;
	PxScene* lockedScene = nullptr;
	for ( int i = 0; i < count; i++ )
	{
		const ua3_soa_body_sync& e = entries[i];
		if ( e.actor == 0 || e.world_pos == nullptr || e.world_rot == nullptr || e.slot < 0 )
			continue;
		PxRigidActor* actor = body_of( e.actor );
		if ( actor == nullptr )
			continue;
		PxScene* scene = actor->getScene();
		if ( scene != lockedScene )
		{
			if ( lockedScene != nullptr ) lockedScene->unlockWrite();
			lockedScene = scene;
			if ( lockedScene != nullptr ) lockedScene->lockWrite();
		}
		const float* p = e.world_pos + static_cast<size_t>( e.slot ) * 3;
		const float* q = e.world_rot + static_cast<size_t>( e.slot ) * 4;
		PxTransform pose( PxVec3( p[0], p[1], p[2] ), safe_normalized_quat( PxQuat( q[0], q[1], q[2], q[3] ) ) );
		if ( e.flags & 1 )
		{
			actor->setGlobalPose( pose );
		}
		if ( e.flags & 2 )
		{
			if ( PxRigidDynamic* body = actor->is<PxRigidDynamic>() )
			{
				if ( body->getRigidBodyFlags() & PxRigidBodyFlag::eKINEMATIC )
					body->setKinematicTarget( pose );
				else if ( !( e.flags & 1 ) )
					body->setGlobalPose( pose );
			}
		}
	}
	if ( lockedScene != nullptr ) lockedScene->unlockWrite();
}

static PxVec3 mask_axes( PxVec3 velocity, int axes )
{
	if ( axes & 1 ) velocity.x = 0.0f;
	if ( axes & 2 ) velocity.y = 0.0f;
	if ( axes & 4 ) velocity.z = 0.0f;
	return velocity;
}

UA3_API void ua3_body_publish_constraints( uint64_t id, int locks )
{
	StateSharedGuard stateLock;
	PxRigidDynamic* body = dynamic_of( id );
	if ( body == nullptr ) return;
	SceneWriteGuard sceneLock( body->getScene() );
	if ( body->getRigidBodyFlags().isSet( PxRigidBodyFlag::eKINEMATIC ) || body->isSleeping() ) return;
	const PxTransform pose = body->getGlobalPose();
	if ( locks & 7 ) body->setLinearVelocity( mask_axes( body->getLinearVelocity(), locks ), false );
	int angularAxes = ( locks >> 3 ) & 7;
	if ( angularAxes )
	{
		const PxQuat axes = pose.q * body->getCMassLocalPose().q;
		body->setAngularVelocity( axes.rotate( mask_axes( axes.rotateInv( body->getAngularVelocity() ), angularAxes ) ), false );
	}
	body->setGlobalPose( pose, false );
}

// A body's pose, linear velocity, and state flags, as ua3_bodies_state reads them.
static constexpr uint32_t UA3_BODY_STATE_AWAKE = 1u << 0;

struct ua3_body_state
{
	ua3_vec3 position;
	ua3_quat rotation;
	ua3_vec3 linear_velocity;
	uint32_t flags;
};
static_assert( sizeof( ua3_body_state ) == 44, "ua3_body_state is 44 bytes" );

// The pose, linear velocity, and awake flag of many bodies in one call (around a step); an id
// that names no body reads as the identity pose at rest and asleep.
UA3_API void ua3_bodies_state( const uint64_t* ids, int count, ua3_body_state* output )
{
	if ( ids == nullptr || output == nullptr || count <= 0 ) return;
	StateSharedGuard stateLock;
	PxScene* lockedScene = nullptr;
	for ( int i = 0; i < count; i++ )
	{
		PxRigidActor* actor = body_of( ids[i] );
		PxScene* scene = actor != nullptr ? actor->getScene() : nullptr;
		if ( scene != lockedScene )
		{
			if ( lockedScene != nullptr ) lockedScene->unlockRead();
			lockedScene = scene;
			if ( lockedScene != nullptr ) lockedScene->lockRead();
		}
		PxTransform pose = actor != nullptr ? actor->getGlobalPose() : PxTransform( PxIdentity );
		PxRigidDynamic* dynamic = actor != nullptr ? actor->is<PxRigidDynamic>() : nullptr;
		uint32_t flags = 0;
		if ( scene != nullptr )
		{
			if ( dynamic != nullptr )
			{
				if ( !dynamic->isSleeping() ) flags |= UA3_BODY_STATE_AWAKE;
			}
			else if ( auto* link = actor->is<PxArticulationLink>() )
			{
				if ( !link->getArticulation().isSleeping() ) flags |= UA3_BODY_STATE_AWAKE;
			}
		}
		output[i].position = pose.p;
		output[i].rotation = { pose.q.x, pose.q.y, pose.q.z, pose.q.w };
		output[i].linear_velocity = dynamic != nullptr ? dynamic->getLinearVelocity() : PxVec3( 0.0f );
		output[i].flags = flags;
	}
	if ( lockedScene != nullptr ) lockedScene->unlockRead();
}

// Moves a kinematic body to a pose over the next step (Rigidbody.MovePosition/MoveRotation).
UA3_API void ua3_body_set_target_transform( uint64_t id, ua3_vec3 positionIn, ua3_quat rotationIn, float timeStep )
{
	PxVec3 position = positionIn;
	PxQuat rotation = rotationIn;
	(void)timeStep;
	StateSharedGuard stateLock;
	PxRigidDynamic* body = dynamic_of( id );
	if ( body == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( body->getScene() );
	PxTransform target( position, safe_normalized_quat( rotation ) );
	if ( body->getRigidBodyFlags() & PxRigidBodyFlag::eKINEMATIC )
	{
		body->setKinematicTarget( target );
	}
	else
	{
		body->setGlobalPose( target );
	}
}

UA3_API ua3_vec3 ua3_body_get_linear_velocity( uint64_t id )
{
	StateSharedGuard stateLock;
	PxRigidActor* actor = body_of( id );
	PxRigidBody* body = actor != nullptr ? actor->is<PxRigidBody>() : nullptr;
	if ( body == nullptr ) return PxVec3( 0.0f );
	SceneReadGuard sceneLock( body->getScene() );
	return body->getLinearVelocity();
}

UA3_API void ua3_body_set_linear_velocity( uint64_t id, ua3_vec3 vIn )
{
	PxVec3 v = vIn;
	StateSharedGuard stateLock;
	PxRigidDynamic* body = dynamic_of( id );
	if ( body == nullptr ) return;
	SceneWriteGuard sceneLock( body->getScene() );
	if ( !( body->getRigidBodyFlags() & PxRigidBodyFlag::eKINEMATIC ) )
	{
		body->setLinearVelocity( v, !v.isZero() );
	}
}

UA3_API ua3_vec3 ua3_body_get_angular_velocity( uint64_t id )
{
	StateSharedGuard stateLock;
	PxRigidDynamic* body = dynamic_of( id );
	if ( body == nullptr ) return PxVec3( 0.0f );
	SceneReadGuard sceneLock( body->getScene() );
	return body->getAngularVelocity();
}

UA3_API void ua3_body_set_angular_velocity( uint64_t id, ua3_vec3 vIn )
{
	PxVec3 v = vIn;
	StateSharedGuard stateLock;
	PxRigidDynamic* body = dynamic_of( id );
	if ( body == nullptr ) return;
	SceneWriteGuard sceneLock( body->getScene() );
	if ( !( body->getRigidBodyFlags() & PxRigidBodyFlag::eKINEMATIC ) )
	{
		body->setAngularVelocity( v, !v.isZero() );
	}
}

UA3_API ua3_vec3 ua3_body_get_point_velocity( uint64_t id, ua3_vec3 worldPointIn )
{
	PxVec3 worldPoint = worldPointIn;
	StateSharedGuard stateLock;
	PxRigidDynamic* body = dynamic_of( id );
	if ( body == nullptr ) return PxVec3( 0.0f );
	SceneReadGuard sceneLock( body->getScene() );
	return PxRigidBodyExt::getVelocityAtPos( *body, worldPoint );
}

UA3_API ua3_vec3 ua3_body_get_world_center( uint64_t id )
{
	StateSharedGuard stateLock;
	PxRigidActor* actor = body_of( id );
	if ( actor == nullptr )
	{
		return PxVec3( 0.0f );
	}
	SceneReadGuard sceneLock( actor->getScene() );
	if ( PxRigidBody* body = actor->is<PxRigidBody>() )
	{
		return actor->getGlobalPose().transform( body->getCMassLocalPose().p );
	}
	return actor->getGlobalPose().p;
}

// kind: 0 force at point, 1 force at center, 2 torque, 3 impulse at point, 4 impulse at center,
// 5 angular impulse.
UA3_API void ua3_body_apply( uint64_t id, int kind, ua3_vec3 vectorIn, ua3_vec3 pointIn )
{
	PxVec3 vector = vectorIn;
	PxVec3 point = pointIn;
	StateSharedGuard stateLock;
	PxRigidDynamic* body = dynamic_of( id );
	if ( body == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( body->getScene() );
	if ( body->getRigidBodyFlags() & PxRigidBodyFlag::eKINEMATIC )
	{
		return;
	}
	switch ( kind )
	{
		case 0:
			PxRigidBodyExt::addForceAtPos( *body, vector, point, PxForceMode::eFORCE );
			break;
		case 1:
			body->addForce( vector, PxForceMode::eFORCE );
			break;
		case 2:
			body->addTorque( vector, PxForceMode::eFORCE );
			break;
		case 3:
			PxRigidBodyExt::addForceAtPos( *body, vector, point, PxForceMode::eIMPULSE );
			break;
		case 4:
			body->addForce( vector, PxForceMode::eIMPULSE );
			break;
		default:
			body->addTorque( vector, PxForceMode::eIMPULSE );
			break;
	}
}

// The mass of the body's simulation shapes at their densities: mass, local center of mass and the
// rotational inertia about that center (columns of a 3x3 matrix, in the body frame).
UA3_API void ua3_body_shape_mass( uint64_t id, float* mass, PxVec3* center, PxMat33* inertia )
{
	*mass = 0.0f;
	*center = PxVec3( 0.0f );
	*inertia = PxMat33( PxZero );
	StateSharedGuard stateLock;
	PxRigidDynamic* body = dynamic_of( id );
	if ( body == nullptr )
	{
		return;
	}
	SceneReadGuard sceneLock( body->getScene() );
	const PxU32 nbShapes = body->getNbShapes();
	if ( nbShapes == 0 )
	{
		return;
	}
	PxShape* stackShapes[16];
	PxMassProperties stackParts[16];
	PxTransform stackPoses[16];
	std::vector<PxShape*> heapShapes;
	std::vector<PxMassProperties> heapParts;
	std::vector<PxTransform> heapPoses;
	PxShape** shapesPtr = stackShapes;
	PxMassProperties* partsPtr = stackParts;
	PxTransform* posesPtr = stackPoses;
	if ( nbShapes > 16 )
	{
		heapShapes.resize( nbShapes );
		heapParts.resize( nbShapes );
		heapPoses.resize( nbShapes );
		shapesPtr = heapShapes.data();
		partsPtr = heapParts.data();
		posesPtr = heapPoses.data();
	}
	body->getShapes( shapesPtr, nbShapes );
	// Each shape's mass properties at its own density, summed (the inertia about the common
	// center of mass).
	PxU32 partCount = 0;
	for ( PxU32 i = 0; i < nbShapes; ++i )
	{
		PxShape* shape = shapesPtr[i];
		if ( shape->getFlags() & PxShapeFlag::eSIMULATION_SHAPE )
		{
			const ShapeInfo* si = info( shape );
			const PxReal density = si != nullptr ? si->density : 1.0f;
			partsPtr[partCount] = PxRigidBodyExt::computeMassPropertiesFromShapes( &shape, 1 ) * density;
			posesPtr[partCount] = PxTransform( PxIdentity );
			++partCount;
		}
	}
	if ( partCount == 0 )
	{
		return;
	}
	PxMassProperties properties = PxMassProperties::sum( partsPtr, posesPtr, partCount );
	*mass = properties.mass;
	*center = properties.centerOfMass;
	*inertia = properties.inertiaTensor;
}

UA3_API void ua3_body_set_mass( uint64_t id, float mass, ua3_vec3 centerIn, const PxMat33* inertia )
{
	PxVec3 center = centerIn;
	StateSharedGuard stateLock;
	PxRigidDynamic* body = dynamic_of( id );
	if ( body == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( body->getScene() );
	PxQuat frame;
	PxVec3 diagonal = PxDiagonalize( *inertia, frame );
	body->setMass( mass );
	body->setCMassLocalPose( PxTransform( center, frame ) );
	body->setMassSpaceInertiaTensor( PxVec3( PxMax( diagonal.x, 0.0f ), PxMax( diagonal.y, 0.0f ), PxMax( diagonal.z, 0.0f ) ) );
}

UA3_API void ua3_body_set_damping( uint64_t id, float linear, float angular )
{
	StateSharedGuard stateLock;
	if ( PxRigidDynamic* body = dynamic_of( id ) )
	{
		SceneWriteGuard sceneLock( body->getScene() );
		body->setLinearDamping( linear );
		body->setAngularDamping( angular );
	}
}

UA3_API void ua3_body_set_gravity_scale( uint64_t id, float scale )
{
	StateSharedGuard stateLock;
	if ( PxRigidDynamic* body = dynamic_of( id ) )
	{
		SceneWriteGuard sceneLock( body->getScene() );
		body->setActorFlag( PxActorFlag::eDISABLE_GRAVITY, scale == 0.0f );
	}
}

UA3_API int ua3_body_is_awake( uint64_t id )
{
	StateSharedGuard stateLock;
	PxRigidActor* actor = body_of( id );
	if ( actor == nullptr ) return 0;
	PxScene* scene = actor->getScene();
	if ( scene == nullptr ) return 0;
	SceneReadGuard sceneLock( scene );
	if ( auto* body = actor->is<PxRigidDynamic>() ) return !body->isSleeping();
	if ( auto* link = actor->is<PxArticulationLink>() ) return !link->getArticulation().isSleeping();
	return 0;
}

UA3_API void ua3_body_set_awake( uint64_t id, int awake )
{
	StateSharedGuard stateLock;
	PxRigidDynamic* body = dynamic_of( id );
	if ( body == nullptr )
	{
		return;
	}
	PxScene* scene = body->getScene();
	if ( scene == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( scene );
	if ( awake )
	{
		body->wakeUp();
	}
	else if ( !( body->getRigidBodyFlags() & PxRigidBodyFlag::eKINEMATIC ) )
	{
		body->putToSleep();
	}
}

UA3_API void ua3_body_enable_sleep( uint64_t id, int flag )
{
	StateSharedGuard stateLock;
	if ( PxRigidDynamic* body = dynamic_of( id ) )
	{
		SceneWriteGuard sceneLock( body->getScene() );
		body->setSleepThreshold( flag ? s_sleepThreshold : 0.0f );
	}
}

UA3_API void ua3_body_set_sleep_threshold( uint64_t id, float threshold )
{
	StateSharedGuard stateLock;
	if ( PxRigidDynamic* body = dynamic_of( id ) )
	{
		SceneWriteGuard sceneLock( body->getScene() );
		body->setSleepThreshold( threshold );
	}
}

UA3_API void ua3_body_set_locks( uint64_t id, int locks )
{
	StateSharedGuard stateLock;
	if ( PxRigidDynamic* body = dynamic_of( id ) )
	{
		SceneWriteGuard sceneLock( body->getScene() );
		body->setRigidDynamicLockFlags( PxRigidDynamicLockFlags( static_cast<PxU8>( locks & 63 ) ) );
	}
}

// The body's collision detection mode (Unity's CollisionDetectionMode, 0-3; others are Discrete).
// Works for both Rigidbody (PxRigidDynamic) and ArticulationBody (PxArticulationLink).
// Its shapes carry it into the filter shader, so a change refilters their pairs.
UA3_API void ua3_body_set_bullet( uint64_t id, int mode )
{
	StateSharedGuard stateLock;
	PxRigidActor* actor = body_of( id );
	PxRigidBody* body = actor != nullptr ? actor->is<PxRigidBody>() : nullptr;
	if ( body == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( body->getScene() );
	apply_ccd( body, ccd_mode_of( mode ) );
	const PxU32 total = body->getNbShapes();
	PxShape* stackShapes[8];
	for ( PxU32 offset = 0; offset < total; )
	{
		const PxU32 n = body->getShapes( stackShapes, 8, offset );
		if ( n == 0 ) break;
		for ( PxU32 i = 0; i < n; ++i )
		{
			PxShape* shape = stackShapes[i];
			if ( info( shape ) != nullptr && filter_flags( shape, body ) != shape->getSimulationFilterData().word2 )
			{
				set_filter_flags( shape, body );
			}
		}
		offset += n;
	}
}

UA3_API void ua3_body_set_enabled( uint64_t id, int enabled )
{
	StateSharedGuard stateLock;
	if ( PxRigidActor* actor = body_of( id ) )
	{
		SceneWriteGuard sceneLock( actor->getScene() );
		actor->setActorFlag( PxActorFlag::eDISABLE_SIMULATION, enabled == 0 );
	}
}

UA3_API void ua3_body_set_max_angular_velocity( uint64_t id, float value )
{
	StateSharedGuard stateLock;
	if ( PxRigidDynamic* body = dynamic_of( id ) )
	{
		SceneWriteGuard sceneLock( body->getScene() );
		body->setMaxAngularVelocity( value );
	}
}

UA3_API void ua3_body_set_max_depenetration( uint64_t id, float value )
{
	StateSharedGuard stateLock;
	if ( PxRigidDynamic* body = dynamic_of( id ) )
	{
		SceneWriteGuard sceneLock( body->getScene() );
		body->setMaxDepenetrationVelocity( value );
	}
}

UA3_API void ua3_body_set_solver_iterations( uint64_t id, int position, int velocity )
{
	StateSharedGuard stateLock;
	if ( PxRigidDynamic* body = dynamic_of( id ) )
	{
		SceneWriteGuard sceneLock( body->getScene() );
		body->setSolverIterationCounts( static_cast<PxU32>( PxMax( position, 1 ) ), static_cast<PxU32>( PxMax( velocity, 0 ) ) );
	}
}

// ------------------------------------------------------------------------------------- shapes

struct ua3_shape_def
{
	float density;
	float friction; // dynamic
	float restitution;
	uint64_t material; // combine modes: bits 0-1 friction, 2-3 bounce
	uint64_t categoryBits;
	uint64_t maskBits;
	int isSensor;
	int enableSensorEvents;
	int enableContactEvents;
	int updateBodyMass;
	float staticFriction;
	float contactOffset;
	int layerFlags; // LayerOverride | LayerNoContacts
	int layerPriority; // Collider.layerOverridePriority
	uint64_t existingShape;
};

namespace
{
// A shape's query filter data: word0 its layer's bit (scene queries test it against their mask),
// word1/word2 its actor (wheel rays skip their own vehicle's shapes), word3 1 for triggers.
PxFilterData query_data( PxU32 category, const PxRigidActor* actor, bool trigger )
{
	uint64_t a = pack( actor );
	return PxFilterData( category, static_cast<PxU32>( a ), static_cast<PxU32>( a >> 32 ), trigger ? 1u : 0u );
}

uint64_t attach( uint64_t bodyId, const ua3_shape_def* def, const PxGeometry& geometry, const PxTransform& local )
{
	if ( def == nullptr ) return 0;
	StateUniqueGuard stateLock;
	if ( !stateLock ) return 0;
	PxRigidActor* actor = body_of( bodyId );
	if ( actor == nullptr )
	{
		return 0;
	}
	PxShape* shape = shape_of( def->existingShape );
	PxScene* targetScene = actor->getScene();
	PxScene* prevScene = shape != nullptr ? scene_of_shape( shape ) : nullptr;
	DualSceneWriteGuard sceneLock( targetScene, prevScene );

	PxShapeFlags flags = PxShapeFlag::eSCENE_QUERY_SHAPE | PxShapeFlag::eVISUALIZATION;
	flags |= def->isSensor ? PxShapeFlag::eTRIGGER_SHAPE : PxShapeFlag::eSIMULATION_SHAPE;
	PxMaterial* m = material_locked( def->staticFriction, def->friction, def->restitution, def->material );
	if ( m == nullptr )
	{
		return 0;
	}
	bool retained = shape != nullptr && shape->getGeometryType() == geometry.getType();
	if ( !retained ) shape = s_physics->createShape( geometry, *m, true, flags );
	if ( shape == nullptr )
	{
		return 0;
	}
	PxRigidActor* previousActor = retained ? shape->getActor() : nullptr;
	PxFilterData before = shape->getSimulationFilterData();
	bool transfer = retained && previousActor != actor;
	if ( transfer )
	{
		shape->acquireReference();
		if ( previousActor ) previousActor->detachShape( *shape );
	}
	if ( retained )
	{
		shape->setGeometry( geometry );
		shape->setMaterials( &m, 1 );
		shape->setFlags( flags );
	}
	shape->setLocalPose( local );
	shape->setContactOffset( def->contactOffset > 0.0f ? def->contactOffset : s_contactOffset );
	shape->setRestOffset( 0.0f );
	ShapeInfo* i = retained ? info( shape ) : new ShapeInfo{};
	if ( retained && prevScene != nullptr && prevScene != targetScene )
	{
		scrub_shape_world( static_cast<World*>( prevScene->userData ), shape );
		i->ignores = 0;
	}
	i->density = def->density;
	i->contactEvents = def->enableContactEvents != 0;
	i->sensorEvents = def->enableSensorEvents != 0;
	i->layers = def->layerFlags;
	i->scene = targetScene;
	shape->userData = i;
	PxFilterData simulation( static_cast<PxU32>( def->categoryBits ), static_cast<PxU32>( def->maskBits ), 0, static_cast<PxU32>( def->layerPriority ) );
	shape->setSimulationFilterData( simulation );
	set_filter_flags( shape, actor );
	shape->setQueryFilterData( query_data( static_cast<PxU32>( def->categoryBits ), actor, def->isSensor != 0 ) );
	if ( !retained || transfer )
	{
		if ( !actor->attachShape( *shape ) )
		{
			World* prevWorld = prevScene != nullptr ? static_cast<World*>( prevScene->userData ) : world_of_actor( previousActor );
			forget_shape( prevWorld, shape );
			shape->release();
			return 0;
		}
		shape->release(); // the actor holds it
	}
	else if ( filter_changed( before, shape->getSimulationFilterData() ) )
	{
		refilter( shape );
		invalidate_controllers( world_of_actor( actor ) );
	}
	s_shapes.insert( shape );
	return pack( shape );
}

// The rotation that turns PhysX's capsule axis (x) onto a direction.
// The extra normalization changes nearly parallel capsule sweep witnesses.
// Query controls measure the unnormalized shortest-arc construction; endpoint
// shape creation keeps its previous frame. No returned contacts are adjusted.
PxQuat axis_rotation( const PxVec3& direction, bool normalize = true )
{
	PxVec3 d = direction.getNormalized();
	PxVec3 x( 1.0f, 0.0f, 0.0f );
	float c = x.dot( d );
	if ( c > 0.999999f )
	{
		return PxQuat( PxIdentity );
	}
	if ( c < -0.999999f )
	{
		return normalize ? PxQuat( PxPi, PxVec3( 0.0f, 1.0f, 0.0f ) ) : PxQuat( 0.0f, 1.0f, 0.0f, 0.0f );
	}
	PxVec3 axis = x.cross( d );
	float s = PxSqrt( ( 1.0f + c ) * 2.0f );
	PxQuat result( axis.x / s, axis.y / s, axis.z / s, s * 0.5f );
	return normalize ? safe_normalized_quat( result ) : result;
}
} // namespace

UA3_API uint64_t ua3_shape_sphere( uint64_t body, const ua3_shape_def* def, ua3_vec3 centerIn, float radius )
{
	PxVec3 center = centerIn;
	return attach( body, def, PxSphereGeometry( PxMax( radius, 1e-5f ) ), PxTransform( center ) );
}

// Collider geometry carries its measured local frame. Endpoint queries below
// retain their own direction convention; no contact points are rewritten.
UA3_API uint64_t ua3_shape_capsule_geometry( uint64_t body, const ua3_shape_def* def,
    ua3_vec3 centerIn, ua3_quat rotationIn, float radius, float halfHeight )
{
    return attach( body, def, PxCapsuleGeometry( PxMax( radius, 1e-5f ), halfHeight ),
        PxTransform( PxVec3( centerIn ), safe_normalized_quat( rotationIn ) ) );
}

UA3_API uint64_t ua3_shape_capsule( uint64_t body, const ua3_shape_def* def, ua3_vec3 center1In, ua3_vec3 center2In, float radius )
{
	PxVec3 center1 = center1In;
	PxVec3 center2 = center2In;
	PxVec3 axis = center2 - center1;
	float half = axis.magnitude() * 0.5f;
	if ( half < 1e-6f )
	{
		return attach( body, def, PxSphereGeometry( PxMax( radius, 1e-5f ) ), PxTransform( ( center1 + center2 ) * 0.5f ) );
	}
	return attach( body, def, PxCapsuleGeometry( PxMax( radius, 1e-5f ), half ), PxTransform( ( center1 + center2 ) * 0.5f, axis_rotation( axis ) ) );
}

UA3_API uint64_t ua3_shape_box( uint64_t body, const ua3_shape_def* def, ua3_vec3 centerIn, ua3_quat rotationIn, ua3_vec3 halfExtentsIn )
{
	PxVec3 center = centerIn;
	PxQuat rotation = rotationIn;
	PxVec3 halfExtents = halfExtentsIn;
	PxVec3 h( PxMax( halfExtents.x, 1e-5f ), PxMax( halfExtents.y, 1e-5f ), PxMax( halfExtents.z, 1e-5f ) );
	return attach( body, def, PxBoxGeometry( h ), PxTransform( center, safe_normalized_quat( rotation ) ) );
}

// Convex hull data cooked from collider-local (localFrame != 0) or body-frame (localFrame == 0)
// points; released when the caller and every shape using it let go.
UA3_API void* ua3_hull_create( const PxVec3* points, int count, int localFrame )
{
	if ( count < 4 || points == nullptr || !ensure_sdk() )
	{
		return nullptr;
	}
	PxConvexMeshDesc desc;
	desc.points.count = static_cast<PxU32>( count );
	desc.points.stride = sizeof( PxVec3 );
	desc.points.data = points;
	desc.flags = PxConvexFlag::eCOMPUTE_CONVEX;
	if ( !localFrame ) desc.flags |= PxConvexFlag::eSHIFT_VERTICES;
	desc.vertexLimit = 255;
	std::lock_guard<std::mutex> cookLock( s_cookingMutex );
	return s_cooking->createConvexMesh( desc, s_physics->getPhysicsInsertionCallback() );
}

UA3_API void ua3_hull_destroy( void* hull )
{
	if ( hull != nullptr )
	{
		static_cast<PxConvexMesh*>( hull )->release();
	}
}

UA3_API uint64_t ua3_shape_hull_cached( uint64_t body, const ua3_shape_def* def, const void* hull,
	ua3_vec3 position, ua3_quat rotation )
{
	if ( hull == nullptr )
	{
		return 0;
	}
	const PxTransform localPose{ PxVec3( position ), PxQuat( rotation ) };
	if ( !localPose.isValid() ) return 0;
	PxConvexMesh* mesh = const_cast<PxConvexMesh*>( static_cast<const PxConvexMesh*>( hull ) );
	return attach( body, def, PxConvexMeshGeometry( mesh ), localPose );
}

// Convex points and their rigid local pose. The compatibility argument selects
// collider-local cooking or the previous body-frame cooking; 0 when no hull is made.
UA3_API uint64_t ua3_shape_hull( uint64_t body, const ua3_shape_def* def, const PxVec3* points, int count,
	ua3_vec3 position, ua3_quat rotation, int localFrame )
{
	const PxTransform localPose{ PxVec3( position ), PxQuat( rotation ) };
	if ( !localPose.isValid() ) return 0;
	PxConvexMesh* mesh = static_cast<PxConvexMesh*>( ua3_hull_create( points, count, localFrame ) );
	if ( mesh == nullptr )
	{
		return 0;
	}
	uint64_t shape = attach( body, def, PxConvexMeshGeometry( mesh ), localPose );
	mesh->release(); // the shape holds it
	return shape;
}

// Triangle mesh data (Unity's winding: the cross product of a front face's edges points out, as
// in PhysX); released when the caller and every shape using it let go.
//
// The triangle count's low 27 bits are the count; bits 27-30 name the MeshCollider cooking
// options turned off (0: Unity's default, every option on, which is how the SDK's cooking is set
// up): 1 CookForFasterSimulation off, 2 EnableMeshCleaning off, 4 WeldColocatedVertices off,
// 8 UseFastMidphase off. The mapping to PhysX's cooking parameters is Unbound's choice
// (unmeasured): faster cooking is the midphase's fast-cooking setting (BVH33's cooking hint,
// BVH34's largest leaf), no cleaning is eDISABLE_CLEAN_MESH, no welding clears eWELD_VERTICES
// (with the SDK's weld tolerance 0 the cleaning still merges vertices at the same position, so the
// managed side reports that case), and the legacy midphase is BVH33 (R-trees).
UA3_API void* ua3_mesh_create( const PxVec3* vertices, int vertexCount, const int32_t* indices, int triangleCount )
{
	if ( !ensure_sdk() )
	{
		return nullptr;
	}
	const int countBits = 27;
	const int options = ( triangleCount >> countBits ) & 0xf;
	triangleCount &= ( 1 << countBits ) - 1;
	PxTriangleMeshDesc desc;
	desc.points.count = static_cast<PxU32>( vertexCount );
	desc.points.stride = sizeof( PxVec3 );
	desc.points.data = vertices;
	desc.triangles.count = static_cast<PxU32>( triangleCount );
	desc.triangles.stride = 3 * sizeof( int32_t );
	desc.triangles.data = indices;
	std::lock_guard<std::mutex> cookLock( s_cookingMutex );
	if ( options == 0 )
	{
		return s_cooking->createTriangleMesh( desc, s_physics->getPhysicsInsertionCallback() );
	}
	const PxCookingParams unity = s_cooking->getParams();
	PxCookingParams params = unity;
	if ( options & 2 )
	{
		params.meshPreprocessParams |= PxMeshPreprocessingFlag::eDISABLE_CLEAN_MESH;
	}
	if ( options & 4 )
	{
		params.meshPreprocessParams.clear( PxMeshPreprocessingFlag::eWELD_VERTICES );
	}
	if ( options & 8 )
	{
		params.midphaseDesc = PxMeshMidPhase::eBVH33;
	}
	if ( options & 1 )
	{
		if ( params.midphaseDesc.getType() == PxMeshMidPhase::eBVH33 )
		{
			params.midphaseDesc.mBVH33Desc.meshCookingHint = PxMeshCookingHint::eCOOKING_PERFORMANCE;
		}
		else
		{
			params.midphaseDesc.mBVH34Desc.numPrimsPerLeaf = 15;
		}
	}
	s_cooking->setParams( params );
	PxTriangleMesh* mesh = s_cooking->createTriangleMesh( desc, s_physics->getPhysicsInsertionCallback() );
	s_cooking->setParams( unity );
	return mesh;
}

UA3_API void ua3_mesh_destroy( void* mesh )
{
	if ( mesh != nullptr )
	{
		static_cast<PxTriangleMesh*>( mesh )->release();
	}
}

UA3_API uint64_t ua3_shape_mesh( uint64_t body, const ua3_shape_def* def, const void* mesh, ua3_vec3 scaleIn )
{
	PxVec3 scale = scaleIn;
	if ( mesh == nullptr )
	{
		return 0;
	}
	PxTriangleMesh* m = const_cast<PxTriangleMesh*>( static_cast<const PxTriangleMesh*>( mesh ) );
	return attach( body, def, PxTriangleMeshGeometry( m, PxMeshScale( scale ) ), PxTransform( PxIdentity ) );
}

UA3_API uint64_t ua3_shape_mesh_posed( uint64_t body, const ua3_shape_def* def, const void* mesh,
	ua3_vec3 scaleIn, ua3_vec3 position, ua3_quat rotation )
{
	PxVec3 scale = scaleIn;
	if ( mesh == nullptr )
	{
		return 0;
	}
	const PxTransform localPose{ PxVec3( position ), safe_normalized_quat( PxQuat( rotation ) ) };
	if ( !localPose.isValid() ) return 0;
	PxTriangleMesh* m = const_cast<PxTriangleMesh*>( static_cast<const PxTriangleMesh*>( mesh ) );
	return attach( body, def, PxTriangleMeshGeometry( m, PxMeshScale( scale ) ), localPose );
}

// A terrain's height field as Unity builds it: rows along x, columns along z, heights as Unity's
// 16-bit samples, a hole flag per cell, tessellation flag per sample.
UA3_API void* ua3_height_field_samples( const int16_t* heights, const uint8_t* holes, int rows, int columns, int tessellate )
{
	if ( !ensure_sdk() || rows < 2 || columns < 2 )
	{
		return nullptr;
	}
	std::vector<PxHeightFieldSample> samples( static_cast<size_t>( rows ) * columns );
	for ( int r = 0; r < rows; ++r )
	{
		for ( int c = 0; c < columns; ++c )
		{
			PxHeightFieldSample& s = samples[static_cast<size_t>( r ) * columns + c];
			s.height = heights[static_cast<size_t>( r ) * columns + c];
			bool hole = r < rows - 1 && c < columns - 1 && holes != nullptr && holes[static_cast<size_t>( r ) * ( columns - 1 ) + c] != 0;
			s.materialIndex0 = hole ? PxHeightFieldMaterial::eHOLE : 0;
			s.materialIndex1 = hole ? PxHeightFieldMaterial::eHOLE : 0;
			if ( tessellate )
			{
				s.setTessFlag();
			}
		}
	}
	PxHeightFieldDesc desc;
	desc.format = PxHeightFieldFormat::eS16_TM;
	desc.nbRows = static_cast<PxU32>( rows );
	desc.nbColumns = static_cast<PxU32>( columns );
	desc.samples.data = samples.data();
	desc.samples.stride = sizeof( PxHeightFieldSample );
	std::lock_guard<std::mutex> cookLock( s_cookingMutex );
	return s_cooking->createHeightField( desc, s_physics->getPhysicsInsertionCallback() );
}

UA3_API void ua3_height_field_destroy( void* heightField )
{
	if ( heightField != nullptr )
	{
		static_cast<PxHeightField*>( heightField )->release();
	}
}

UA3_API uint64_t ua3_shape_height_field_scaled( uint64_t body, const ua3_shape_def* def, const void* heightField, float heightScale,
												float rowScale, float columnScale, ua3_vec3 offsetIn )
{
	PxVec3 offset = offsetIn;
	if ( heightField == nullptr )
	{
		return 0;
	}
	PxHeightField* hf = const_cast<PxHeightField*>( static_cast<const PxHeightField*>( heightField ) );
	PxHeightFieldGeometry geometry( hf, PxMeshGeometryFlags(), heightScale, rowScale, columnScale );
	return attach( body, def, geometry, PxTransform( offset ) );
}

UA3_API void ua3_shape_update_box( uint64_t id, const ua3_shape_def* def, ua3_vec3 centerIn, ua3_quat rotationIn, ua3_vec3 halfExtentsIn )
{
	if ( def == nullptr ) return;
	StateUniqueGuard stateLock;
	if ( !stateLock ) return;
	PxShape* shape = shape_of( id );
	if ( !shape ) return;
	SceneWriteGuard sceneLock( scene_of_shape( shape ) );
	shape->setGeometry( PxBoxGeometry( halfExtentsIn ) );
	PxQuat rotation = rotationIn;
	shape->setLocalPose( PxTransform( centerIn, safe_normalized_quat( rotation ) ) );
	PxMaterial* m = material_locked( def->staticFriction, def->friction, def->restitution, def->material );
	if ( m != nullptr ) shape->setMaterials( &m, 1 );
	shape->setContactOffset( def->contactOffset );
	PxShapeFlags flags = PxShapeFlag::eSCENE_QUERY_SHAPE | PxShapeFlag::eVISUALIZATION;
	flags |= def->isSensor ? PxShapeFlag::eTRIGGER_SHAPE : PxShapeFlag::eSIMULATION_SHAPE;
	shape->setFlags( flags );
	ShapeInfo* i = info( shape );
	i->density = def->density;
	i->contactEvents = def->enableContactEvents != 0;
	i->sensorEvents = def->enableSensorEvents != 0;
	i->layers = def->layerFlags;
	PxFilterData before = shape->getSimulationFilterData();
	PxFilterData after = before;
	after.word0 = static_cast<PxU32>( def->categoryBits );
	after.word1 = static_cast<PxU32>( def->maskBits );
	after.word3 = static_cast<PxU32>( def->layerPriority );
	shape->setSimulationFilterData( after );
	set_filter_flags( shape );
	shape->setQueryFilterData( query_data( after.word0, shape->getActor(), def->isSensor != 0 ) );
	after = shape->getSimulationFilterData();
	if ( filter_changed( before, after ) )
	{
		refilter( shape );
		invalidate_controllers( world_of_actor( shape->getActor() ) );
	}
}

UA3_API void ua3_shape_destroy( uint64_t id, int updateBodyMass )
{
	(void)updateBodyMass;
	StateUniqueGuard stateLock;
	if ( !stateLock ) return;
	PxShape* shape = shape_of( id );
	if ( shape == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( scene_of_shape( shape ) );
	PxRigidActor* actor = shape->getActor();
	forget_shape( world_of_actor( actor ), shape );
	if ( actor != nullptr )
	{
		actor->detachShape( *shape );
	}
}

UA3_API int ua3_shape_is_valid( uint64_t id )
{
	StateSharedGuard stateLock;
	return shape_of( id ) != nullptr;
}

UA3_API int ua3_shape_is_sensor( uint64_t id )
{
	StateSharedGuard stateLock;
	PxShape* shape = shape_of( id );
	if ( shape == nullptr ) return 0;
	SceneReadGuard sceneLock( scene_of_shape( shape ) );
	return ( shape->getFlags() & PxShapeFlag::eTRIGGER_SHAPE ) ? 1 : 0;
}

UA3_API uint64_t ua3_shape_body( uint64_t id )
{
	StateSharedGuard stateLock;
	PxShape* shape = shape_of( id );
	if ( shape == nullptr ) return 0;
	SceneReadGuard sceneLock( scene_of_shape( shape ) );
	return pack( shape->getActor() );
}

UA3_API void ua3_shape_set_material( uint64_t id, float friction, float restitution, uint64_t modes, float staticFriction )
{
	StateUniqueGuard stateLock;
	if ( !stateLock ) return;
	if ( PxShape* shape = shape_of( id ) )
	{
		SceneWriteGuard sceneLock( scene_of_shape( shape ) );
		PxMaterial* m = material_locked( staticFriction, friction, restitution, modes );
		if ( m != nullptr ) shape->setMaterials( &m, 1 );
	}
}

UA3_API void ua3_shape_set_contact_offset( uint64_t id, float contactOffset )
{
	StateSharedGuard stateLock;
	if ( PxShape* shape = shape_of( id ) )
	{
		SceneWriteGuard sceneLock( scene_of_shape( shape ) );
		shape->setContactOffset( contactOffset );
	}
}

UA3_API void ua3_shape_set_filter( uint64_t id, uint64_t categoryBits, uint64_t maskBits, int layerFlags, int layerPriority )
{
	StateSharedGuard stateLock;
	PxShape* shape = shape_of( id );
	if ( shape == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( scene_of_shape( shape ) );
	PxFilterData before = shape->getSimulationFilterData();
	info( shape )->layers = layerFlags;
	PxFilterData data = shape->getSimulationFilterData();
	data.word0 = static_cast<PxU32>( categoryBits );
	data.word1 = static_cast<PxU32>( maskBits );
	data.word3 = static_cast<PxU32>( layerPriority );
	shape->setSimulationFilterData( data );
	set_filter_flags( shape );
	shape->setQueryFilterData( query_data( static_cast<PxU32>( categoryBits ), shape->getActor(), ( shape->getFlags() & PxShapeFlag::eTRIGGER_SHAPE ) ) );
	refilter( shape );
	if ( filter_changed( before, shape->getSimulationFilterData() ) ) invalidate_controllers( world_of_actor( shape->getActor() ) );
}

UA3_API void ua3_shape_set_density( uint64_t id, float density )
{
	StateSharedGuard stateLock;
	if ( PxShape* shape = shape_of( id ) )
	{
		SceneWriteGuard sceneLock( scene_of_shape( shape ) );
		info( shape )->density = density;
	}
}

struct ua3_bounds
{
	PxVec3 lower, upper;
};

UA3_API void ua3_shape_aabb( uint64_t id, ua3_bounds* bounds )
{
	StateSharedGuard stateLock;
	PxShape* shape = shape_of( id );
	if ( shape == nullptr )
	{
		*bounds = { PxVec3( 0.0f ), PxVec3( 0.0f ) };
		return;
	}
	SceneReadGuard sceneLock( scene_of_shape( shape ) );
	PxRigidActor* actor = shape->getActor();
	if ( actor == nullptr )
	{
		*bounds = { PxVec3( 0.0f ), PxVec3( 0.0f ) };
		return;
	}
	PxBounds3 b = PxShapeExt::getWorldBounds( *shape, *actor, 1.0f );
	*bounds = { b.minimum, b.maximum };
}

UA3_API ua3_vec3 ua3_shape_closest_point( uint64_t id, ua3_vec3 targetIn )
{
	PxVec3 target = targetIn;
	StateSharedGuard stateLock;
	PxShape* shape = shape_of( id );
	if ( shape == nullptr )
	{
		return target;
	}
	SceneReadGuard sceneLock( scene_of_shape( shape ) );
	PxRigidActor* actor = shape->getActor();
	if ( actor == nullptr )
	{
		return target;
	}
	PxGeometryHolder geometry = shape->getGeometry();
	PxGeometryType::Enum type = geometry.getType();
	if ( type != PxGeometryType::eSPHERE && type != PxGeometryType::eCAPSULE && type != PxGeometryType::eBOX && type != PxGeometryType::eCONVEXMESH )
	{
		return target;
	}
	PxVec3 closest;
	PxReal d = PxGeometryQuery::pointDistance( target, geometry.any(), PxShapeExt::getGlobalPose( *shape, *actor ), &closest );
	return d > 0.0f ? closest : target;
}

struct ua3_hit
{
	uint64_t shape;
	PxVec3 point;
	PxVec3 normal;
	float fraction;
	int triangleIndex;
	float u, v;
};

// Queries use cooked triangle indices. The public hit names the original mesh triangle,
// including when cooking reordered or removed faces. Convex hull faces are not mesh triangles.
int original_triangle( const PxShape* shape, PxU32 face )
{
    return static_cast<int>( mesh_triangle_index( shape, face ) );
}

ua3_hit query_hit( const PxRaycastHit& hit, float length )
{
	const bool uv = hit.flags.isSet( PxHitFlag::eUV );
	return { pack( hit.shape ), hit.position, hit.normal, length > 0.0f ? hit.distance / length : 0.0f,
		original_triangle( hit.shape, hit.faceIndex ), uv ? hit.u : 0.0f, uv ? hit.v : 0.0f };
}

ua3_hit query_hit( const PxSweepHit& hit, float length )
{
	return { pack( hit.shape ), hit.position, hit.normal, length > 0.0f ? hit.distance / length : 0.0f,
		original_triangle( hit.shape, hit.faceIndex ), 0.0f, 0.0f };
}

UA3_API int ua3_shape_raycast( uint64_t id, ua3_vec3 originIn, ua3_vec3 translationIn, int queryFlags, ua3_hit* hit )
{
	PxVec3 origin = originIn;
	PxVec3 translation = translationIn;
	float length = translation.magnitude();
	if ( !origin.isFinite() || !( length > 0.0f ) || !std::isfinite( length ) )
	{
		return 0;
	}
	StateSharedGuard stateLock;
	PxShape* shape = shape_of( id );
	if ( shape == nullptr )
	{
		return 0;
	}
	SceneReadGuard sceneLock( scene_of_shape( shape ) );
	PxRigidActor* actor = shape->getActor();
	if ( actor == nullptr )
	{
		return 0;
	}
	PxRaycastHit result;
	PxU32 n = PxGeometryQuery::raycast( origin, translation / length, shape->getGeometry().any(), PxShapeExt::getGlobalPose( *shape, *actor ),
										length, cast_flags( PxHitFlag::ePOSITION | PxHitFlag::eNORMAL | PxHitFlag::eFACE_INDEX | PxHitFlag::eUV, queryFlags ), 1, &result );
	if ( n == 0 )
	{
		return 0;
	}
	result.shape = shape;
	*hit = query_hit( result, length );
	return 1;
}

// The touching contact points of a shape in the last step. Returns the number of points; at most
// capacity are written.
UA3_API int ua3_shape_contacts( uint64_t id, ua3_contact* out, int capacity )
{
	StateSharedGuard stateLock;
	PxShape* shape = shape_of( id );
	if ( shape == nullptr )
	{
		return 0;
	}
	PxScene* scene = scene_of_shape( shape );
	SceneReadGuard sceneLock( scene );
	World* world = world_of_actor( shape->getActor() );
	if ( world == nullptr )
	{
		return 0;
	}
	ShapeInfo* si = info( shape );
	if ( si == nullptr || si->contactEpoch != world->contactEpoch )
	{
		return 0;
	}
	uint32_t stackSlots[64];
	std::vector<uint32_t> heapSlots;
	uint32_t activeCount = 0;
	uint32_t idx = si->contactHead;
	const auto& slots = world->contactPairSlots;
	while ( idx != UINT32_MAX )
	{
		const auto& slot = slots[idx];
		if ( slot.dataCount > 0 )
		{
			if ( activeCount < 64 )
			{
				stackSlots[activeCount] = idx;
			}
			else
			{
				if ( activeCount == 64 )
				{
					heapSlots.assign( stackSlots, stackSlots + 64 );
				}
				heapSlots.push_back( idx );
			}
			++activeCount;
		}
		idx = ( slot.first == shape ) ? slot.nextFirst : slot.nextSecond;
	}
	if ( activeCount == 0 )
	{
		return 0;
	}
	uint32_t* active = activeCount <= 64 ? stackSlots : heapSlots.data();
	if ( activeCount > 1 )
	{
		std::sort( active, active + activeCount, [&slots]( uint32_t a, uint32_t b ) {
			const auto& sa = slots[a];
			const auto& sb = slots[b];
			return sa.first != sb.first ? sa.first < sb.first : sa.second < sb.second;
		} );
	}
	int count = 0;
	const auto& pool = world->contactPool;
	for ( uint32_t i = 0; i < activeCount; ++i )
	{
		const auto& slot = slots[active[i]];
		const uint32_t n = slot.dataCount;
		if ( out != nullptr && count < capacity )
		{
			const uint32_t toCopy = static_cast<uint32_t>( PxMin<int>( static_cast<int>( n ), capacity - count ) );
			std::memcpy( out + count, pool.data() + slot.dataStart, toCopy * sizeof( ua3_contact ) );
		}
		count += static_cast<int>( n );
	}
	return count;
}

// ------------------------------------------------------------------------------------ queries

namespace
{
class QueryFilter : public PxQueryFilterCallback
{
public:
	bool hitTriggers = false;
	bool skipInitial = false;
	PxQueryHitType::Enum preFilter( const PxFilterData&, const PxShape* shape, const PxRigidActor*, PxHitFlags& ) override
	{
		if ( !hitTriggers && ( shape->getFlags() & PxShapeFlag::eTRIGGER_SHAPE ) )
		{
			return PxQueryHitType::eNONE;
		}
		return PxQueryHitType::eTOUCH;
	}
	PxQueryHitType::Enum postFilter( const PxFilterData&, const PxQueryHit& hit ) override
	{
        // Only ray/sweep queries enable this test. Reject before touch storage, so ignored
        // initial overlaps cannot reduce the room available for multiple mesh faces.
        if (skipInitial && static_cast<const PxLocationHit&>(hit).distance <= 0.0f)
            return PxQueryHitType::eNONE;
		return PxQueryHitType::eTOUCH;
	}
};

class ClosestQueryFilter : public PxQueryFilterCallback
{
public:
	bool hitTriggers = false;
	float bestDistance = PX_MAX_F32;

	PxQueryHitType::Enum preFilter( const PxFilterData&, const PxShape* shape, const PxRigidActor*, PxHitFlags& ) override
	{
		if ( !hitTriggers && ( shape->getFlags() & PxShapeFlag::eTRIGGER_SHAPE ) )
		{
			return PxQueryHitType::eNONE;
		}
		return PxQueryHitType::eBLOCK;
	}
	PxQueryHitType::Enum postFilter( const PxFilterData&, const PxQueryHit& hit ) override
	{
		const float d = static_cast<const PxLocationHit&>( hit ).distance;
		if ( !( d > 0.0f && d < bestDistance ) )
		{
			return PxQueryHitType::eNONE;
		}
		bestDistance = d;
		return PxQueryHitType::eBLOCK;
	}
};

PxQueryFilterData query_filter( uint64_t maskBits, bool skipInitial = false, bool needPreFilter = true )
{
	PxQueryFlags flags = PxQueryFlag::eSTATIC | PxQueryFlag::eDYNAMIC | PxQueryFlag::eNO_BLOCK;
	if ( needPreFilter )
	{
		flags |= PxQueryFlag::ePREFILTER;
	}
    // eNO_BLOCK converts every post-filter result into a touch, including eNONE.
    // The pre/post filters already return touches for accepted hits.
    if (skipInitial)
    {
        flags.clear(PxQueryFlag::eNO_BLOCK);
        flags |= PxQueryFlag::ePOSTFILTER;
    }
	return PxQueryFilterData( PxFilterData( static_cast<PxU32>( maskBits ), 0, 0, 0 ), flags );
}

// Stream query touches through fixed stack storage. The count includes hits beyond the
// caller's capacity, so allocating callers can grow and repeat without a fixed hit limit.
constexpr PxU32 QueryChunkSize = 64;
thread_local std::vector<PxRaycastHit> rayFaceScratch(QueryChunkSize);
template <typename Hit>
struct CastCollector : PxHitCallback<Hit>
{
    Hit scratch[QueryChunkSize];
    ua3_hit* output;
    int capacity;
    float length;
    bool closest;
    int count = 0;
    float bestDistance = PX_MAX_F32;

    CastCollector(ua3_hit* outputIn, int capacityIn, float lengthIn, bool closestIn, Hit* storage = nullptr, PxU32 storageSize = QueryChunkSize)
        : PxHitCallback<Hit>(storage != nullptr ? storage : scratch, storageSize), output(outputIn), capacity(capacityIn),
          length(lengthIn), closest(closestIn) {}

    PxAgain processTouches(const Hit* hits, PxU32 size) override
    {
        for (PxU32 i = 0; i < size; ++i)
        {
            const Hit& hit = hits[i];
            if (closest)
            {
                if (hit.distance >= bestDistance) continue;
                bestDistance = hit.distance;
                count = 1;
                if (capacity > 0) output[0] = query_hit(hit, length);
            }
            else
            {
                if (count < capacity) output[count] = query_hit(hit, length);
                ++count;
            }
        }
        return true;
    }
};

struct OverlapCollector : PxOverlapCallback
{
    PxOverlapHit scratch[QueryChunkSize];
    uint64_t* output;
    int capacity;
    int count = 0;
    OverlapCollector(uint64_t* outputIn, int capacityIn)
        : PxOverlapCallback(scratch, QueryChunkSize), output(outputIn), capacity(capacityIn) {}
    PxAgain processTouches(const PxOverlapHit* hits, PxU32 size) override
    {
        for (PxU32 i = 0; i < size; ++i)
        {
            if (count < capacity) output[count] = pack(hits[i].shape);
            ++count;
        }
        return true;
    }
};

// The query shapes: kind 0 sphere (a = center, radius), 1 capsule (a, b = centers, radius),
// 2 box (a = center, b = half extents, rotation). Query dimensions, including zero,
// are exact; the positive-size requirement for collider construction is separate.
PxGeometryHolder query_geometry( int kind, PxVec3 a, PxVec3 b, PxQuat rotation, float radius, PxTransform& pose )
{
	PxGeometryHolder holder;
	if ( kind == 0 )
	{
		holder.storeAny( PxSphereGeometry( radius ) );
		pose = PxTransform( a );
	}
	else if ( kind == 1 )
	{
		PxVec3 axis = b - a;
		float half = axis.magnitude() * 0.5f;
		if ( half < 1e-6f )
		{
			holder.storeAny( PxSphereGeometry( radius ) );
			pose = PxTransform( ( a + b ) * 0.5f );
		}
		else
		{
			holder.storeAny( PxCapsuleGeometry( radius, half ) );
			pose = PxTransform( ( a + b ) * 0.5f, axis_rotation( axis, false ) );
		}
	}
	else
	{
		holder.storeAny( PxBoxGeometry( b.x, b.y, b.z ) );
		pose = PxTransform( a, safe_normalized_quat( rotation ) );
	}
	return holder;
}

} // namespace

// Reserve reusable multiple-face storage once before a batch, rather than per command.
UA3_API void ua3_query_reserve(int capacity)
{
    if (capacity > static_cast<int>(rayFaceScratch.size())) rayFaceScratch.resize(capacity);
}

// Ray casts: the closest hit (closest != 0, one hit written) or all hits along the ray. Returns
// the number of hits; at most capacity are written. hitTriggers carries the query flags above.
UA3_API int ua3_raycast( uint32_t id, ua3_vec3 originIn, ua3_vec3 translationIn, uint64_t maskBits, int hitTriggers, int closest, ua3_hit* hits,
						 int capacity )
{
	PxVec3 origin = originIn;
	PxVec3 translation = translationIn;
	float length = translation.magnitude();
	if ( !origin.isFinite() || !( length > 0.0f ) || !std::isfinite( length ) )
	{
		return 0;
	}
	StateSharedGuard stateLock;
	World* world = world_of( id );
	if ( world == nullptr )
	{
		return 0;
	}
	SceneReadGuard sceneLock( world->scene );
	const bool hitTriggerShapes = ( hitTriggers & QueryHitTriggers ) != 0;
	PxHitFlags flags = PxHitFlag::ePOSITION | PxHitFlag::eNORMAL | PxHitFlag::eFACE_INDEX | PxHitFlag::eUV;
	if ( hitTriggers & QueryMultipleFaces ) flags |= PxHitFlag::eMESH_MULTIPLE;
	const PxVec3 unitDir = translation / length;
	const bool multiple = ( hitTriggers & QueryMultipleFaces ) != 0;
	if ( closest != 0 && !multiple )
	{
		PxRaycastBuffer buffer;
		ClosestQueryFilter filter;
		filter.hitTriggers = hitTriggerShapes;
		PxQueryFlags qflags = PxQueryFlag::eSTATIC | PxQueryFlag::eDYNAMIC | PxQueryFlag::ePOSTFILTER;
		if ( !hitTriggerShapes ) qflags |= PxQueryFlag::ePREFILTER;
		PxQueryFilterData qfd( PxFilterData( static_cast<PxU32>( maskBits ), 0, 0, 0 ), qflags );
		world->scene->raycast( origin, unitDir, length, buffer, cast_flags( flags, hitTriggers ), qfd, &filter );
		if ( !buffer.hasBlock ) return 0;
		if ( hits != nullptr && capacity > 0 ) hits[0] = query_hit( buffer.block, length );
		return 1;
	}
    if (multiple) ua3_query_reserve(capacity);
    CastCollector<PxRaycastHit> buffer(hits, capacity, length, closest != 0,
        multiple ? rayFaceScratch.data() : nullptr, multiple ? static_cast<PxU32>(PxMax(capacity, static_cast<int>(QueryChunkSize))) : QueryChunkSize);
	QueryFilter filter;
	filter.hitTriggers = hitTriggerShapes;
    filter.skipInitial = true;
	world->scene->raycast( origin, unitDir, length, buffer,
						   cast_flags( flags, hitTriggers ),
						   query_filter( maskBits, true, !hitTriggerShapes ), &filter );
	return buffer.count;
}

UA3_API int ua3_shapecast( uint32_t id, int kind, ua3_vec3 aIn, ua3_vec3 bIn, ua3_quat rotationIn, float radius, ua3_vec3 translationIn, uint64_t maskBits,
						   int hitTriggers, int closest, ua3_hit* hits, int capacity )
{
	PxVec3 a = aIn;
	PxVec3 b = bIn;
	PxQuat rotation = rotationIn;
	PxVec3 translation = translationIn;
	float length = translation.magnitude();
	if ( !a.isFinite() || !b.isFinite() || !( length > 0.0f ) || !std::isfinite( length )
		|| ( ( kind == 0 || kind == 1 ) && ( !( radius >= 0.0f ) || !std::isfinite( radius ) ) ) )
	{
		return 0;
	}
	StateSharedGuard stateLock;
	World* world = world_of( id );
	if ( world == nullptr )
	{
		return 0;
	}
	SceneReadGuard sceneLock( world->scene );
	PxTransform pose;
	PxGeometryHolder geometry = query_geometry( kind, a, b, rotation, radius, pose );
	const bool hitTriggerShapes = ( hitTriggers & QueryHitTriggers ) != 0;
	const bool initialDepth = ( hitTriggers & QueryInitialDepth ) != 0;
	const PxVec3 unitDir = translation / length;
	PxHitFlags sweepFlags = PxHitFlag::ePOSITION | PxHitFlag::eNORMAL | PxHitFlag::eFACE_INDEX;
	if ( closest != 0 && !initialDepth )
	{
		PxSweepBuffer buffer;
		ClosestQueryFilter filter;
		filter.hitTriggers = hitTriggerShapes;
		PxQueryFlags qflags = PxQueryFlag::eSTATIC | PxQueryFlag::eDYNAMIC | PxQueryFlag::ePOSTFILTER;
		if ( !hitTriggerShapes ) qflags |= PxQueryFlag::ePREFILTER;
		PxQueryFilterData qfd( PxFilterData( static_cast<PxU32>( maskBits ), 0, 0, 0 ), qflags );
		world->scene->sweep( geometry.any(), pose, unitDir, length, buffer,
							 cast_flags( sweepFlags, hitTriggers ), qfd, &filter );
		if ( !buffer.hasBlock ) return 0;
		if ( hits != nullptr && capacity > 0 ) hits[0] = query_hit( buffer.block, length );
		return 1;
	}
	CastCollector<PxSweepHit> buffer(hits, capacity, length, closest != 0);
	QueryFilter filter;
	filter.hitTriggers = hitTriggerShapes;
    filter.skipInitial = !initialDepth && (closest != 0 || (hitTriggers & QuerySkipInitial) != 0);
    if (initialDepth) sweepFlags |= PxHitFlag::eMTD;
	world->scene->sweep( geometry.any(), pose, unitDir, length, buffer,
						 cast_flags( sweepFlags, hitTriggers ), query_filter( maskBits, filter.skipInitial, !hitTriggerShapes ),
						 ( !hitTriggerShapes || filter.skipInitial ) ? &filter : nullptr );
	return buffer.count;
}

// The shapes overlapping a query shape (see query_geometry). Returns their number; at most
// capacity are written.
UA3_API int ua3_overlap( uint32_t id, int kind, ua3_vec3 aIn, ua3_vec3 bIn, ua3_quat rotationIn, float radius, uint64_t maskBits, int hitTriggers,
						 uint64_t* shapes, int capacity )
{
	PxVec3 a = aIn;
	PxVec3 b = bIn;
	PxQuat rotation = rotationIn;
	StateSharedGuard stateLock;
	World* world = world_of( id );
	if ( world == nullptr )
	{
		return 0;
	}
	SceneReadGuard sceneLock( world->scene );
	PxTransform pose;
	PxGeometryHolder geometry = query_geometry( kind, a, b, rotation, radius, pose );
	OverlapCollector buffer(shapes, capacity);
	const bool hitTriggerShapes = hitTriggers != 0;
	QueryFilter filter;
	filter.hitTriggers = hitTriggerShapes;
	world->scene->overlap( geometry.any(), pose, buffer, query_filter( maskBits, false, !hitTriggerShapes ),
						   hitTriggerShapes ? nullptr : &filter );
	return buffer.count;
}

// The shapes whose bounds overlap an axis-aligned box.
UA3_API int ua3_overlap_aabb( uint32_t id, ua3_vec3 lowerIn, ua3_vec3 upperIn, uint64_t maskBits, int hitTriggers, uint64_t* shapes, int capacity )
{
	PxVec3 lower = lowerIn;
	PxVec3 upper = upperIn;
	PxVec3 center = ( lower + upper ) * 0.5f, half = ( upper - lower ) * 0.5f;
	return ua3_overlap( id, 2, center, half, ua3_quat{ 0.0f, 0.0f, 0.0f, 1.0f }, 0.0f, maskBits, hitTriggers, shapes, capacity );
}

// Physics.ComputePenetration: two shapes, each with its actor frame placed at a pose. Returns 1
// when they overlap, with the direction to move the first out of the second and how far.
UA3_API int ua3_shapes_penetration( uint64_t a, ua3_vec3 positionAIn, ua3_quat rotationAIn, uint64_t b, ua3_vec3 positionBIn, ua3_quat rotationBIn,
									ua3_vec3* direction, float* depth )
{
	*direction = ua3_vec3( PxVec3( 0.0f ) );
	*depth = 0.0f;
	StateSharedGuard stateLock;
	PxShape* sa = shape_of( a );
	PxShape* sb = shape_of( b );
	if ( sa == nullptr || sb == nullptr )
	{
		return 0;
	}
	DualSceneReadGuard sceneLock( scene_of_shape( sa ), scene_of_shape( sb ) );
	PxQuat qa = rotationAIn;
	PxQuat qb = rotationBIn;
	PxTransform poseA = PxTransform( positionAIn, safe_normalized_quat( qa ) ) * sa->getLocalPose();
	PxTransform poseB = PxTransform( positionBIn, safe_normalized_quat( qb ) ) * sb->getLocalPose();
	PxVec3 dir;
	PxReal d;
	bool overlap = PxGeometryQuery::computePenetration( dir, d, sa->getGeometry().any(), poseA, sb->getGeometry().any(), poseB );
	if ( !overlap )
	{
		return 0;
	}
	*direction = ua3_vec3( dir );
	*depth = d;
	return 1;
}

// -------------------------------------------------------------------------------------- joints

// Joints as Unity builds them: the joint's own body is actor0 (its frame at the anchor, x along
// the axis), the connected body (or the world, 0) actor1; a ConfigurableJoint with swapBodies
// passes them the other way round. Kinds: 0 D6 (hinge, character, configurable, fixed), 1
// distance (spring). Drive limits are forces.
UA3_API uint64_t ua3_joint_create( uint32_t id, int kind, uint64_t body0, ua3_vec3 position0In, ua3_quat rotation0In, uint64_t body1,
								   ua3_vec3 position1In, ua3_quat rotation1In )
{
	StateUniqueGuard stateLock;
	if ( !stateLock ) return 0;
	World* world = world_of( id );
	PxRigidActor* a0 = body_of( body0 );
	PxRigidActor* a1 = body1 != 0 ? body_of( body1 ) : nullptr;
	if ( world == nullptr || a0 == nullptr || a0->getScene() != world->scene ||
		 ( a1 != nullptr && a1->getScene() != world->scene ) )
	{
		return 0;
	}
	SceneWriteGuard sceneLock( world->scene );
	PxQuat q0 = rotation0In;
	PxQuat q1 = rotation1In;
	PxTransform frame0( position0In, safe_normalized_quat( q0 ) ), frame1( position1In, safe_normalized_quat( q1 ) );
	PxJoint* joint = nullptr;
	if ( kind == 1 )
	{
		joint = PxDistanceJointCreate( *s_physics, a0, frame0, a1, frame1 );
	}
	else
	{
		joint = PxD6JointCreate( *s_physics, a0, frame0, a1, frame1 );
	}
	if ( joint == nullptr )
	{
		return 0;
	}
	joint->setConstraintFlag( PxConstraintFlag::eDRIVE_LIMITS_ARE_FORCES, true );
	s_joints.insert_or_assign( joint, world->scene );
	return pack( joint );
}

UA3_API void ua3_joint_destroy( uint64_t id )
{
	StateUniqueGuard stateLock;
	if ( !stateLock ) return;
	PxScene* scene = nullptr;
	if ( PxJoint* joint = joint_of( id, &scene ) )
	{
		SceneWriteGuard sceneLock( scene );
		s_joints.erase( joint );
		joint->release();
	}
}

UA3_API void ua3_joint_set_frames( uint64_t id, ua3_vec3 position0In, ua3_quat rotation0In, ua3_vec3 position1In, ua3_quat rotation1In )
{
	StateSharedGuard stateLock;
	PxScene* scene = nullptr;
	if ( PxJoint* joint = joint_of( id, &scene ) )
	{
		SceneWriteGuard sceneLock( scene );
		PxQuat q0 = rotation0In;
		PxQuat q1 = rotation1In;
		joint->setLocalPose( PxJointActorIndex::eACTOR0, PxTransform( position0In, safe_normalized_quat( q0 ) ) );
		joint->setLocalPose( PxJointActorIndex::eACTOR1, PxTransform( position1In, safe_normalized_quat( q1 ) ) );
	}
}

// breakForce/breakTorque (PX_MAX for none), collision between the bodies, preprocessing, the
// mass scales (Unity's massScale and connectedMassScale scale both inverse mass and inertia).
UA3_API void ua3_joint_set_common( uint64_t id, float breakForce, float breakTorque, int collision, int preprocessing, float massScale0,
								   float massScale1 )
{
	StateSharedGuard stateLock;
	PxScene* scene = nullptr;
	PxJoint* joint = joint_of( id, &scene );
	if ( joint == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( scene );
	joint->setBreakForce( breakForce, breakTorque );
	joint->setConstraintFlag( PxConstraintFlag::eCOLLISION_ENABLED, collision != 0 );
	joint->setConstraintFlag( PxConstraintFlag::eDISABLE_PREPROCESSING, preprocessing == 0 );
	// Unity's mass scales scale the inverse mass and inertia (measured).
	float inv0 = PxMax( massScale0, 0.0f );
	float inv1 = PxMax( massScale1, 0.0f );
	joint->setInvMassScale0( inv0 );
	joint->setInvInertiaScale0( inv0 );
	joint->setInvMassScale1( inv1 );
	joint->setInvInertiaScale1( inv1 );
}

// The force and torque the joint last applied to actor0 (the joint's own body, or the connected
// body of a swapped joint).
UA3_API void ua3_joint_force( uint64_t id, ua3_vec3* force, ua3_vec3* torque )
{
	PxVec3 f( 0.0f ), t( 0.0f );
	{
		StateSharedGuard stateLock;
		PxScene* scene = nullptr;
		PxJoint* joint = joint_of( id, &scene );
		if ( joint != nullptr )
		{
			SceneReadGuard sceneLock( scene );
			joint->getConstraint()->getForce( f, t );
		}
	}
	*force = ua3_vec3( f );
	*torque = ua3_vec3( t );
}

UA3_API int ua3_joint_is_broken( uint64_t id )
{
	StateSharedGuard stateLock;
	PxScene* scene = nullptr;
	PxJoint* joint = joint_of( id, &scene );
	if ( joint == nullptr ) return 0;
	SceneReadGuard sceneLock( scene );
	return ( joint->getConstraintFlags() & PxConstraintFlag::eBROKEN ) ? 1 : 0;
}

// The joints broken in the last step, with the force that broke them.
UA3_API int ua3_world_broken_joints( uint32_t id, uint64_t* joints, float* forces, int capacity )
{
	StateSharedGuard stateLock;
	World* world = world_of( id );
	if ( world == nullptr )
	{
		return 0;
	}
	SceneReadGuard sceneLock( world->scene );
	int count = static_cast<int>( world->broken.size() );
	for ( int i = 0; i < count && i < capacity; ++i )
	{
		joints[i] = world->broken[i].first;
		PxJoint* joint = joint_of( joints[i] );
		PxVec3 force( 0.0f ), torque( 0.0f );
		if ( joint != nullptr )
		{
			joint->getConstraint()->getForce( force, torque );
		}
		forces[i] = force.magnitude();
	}
	return count;
}

// D6: motion per axis (0 x, 1 y, 2 z, 3 twist, 4 swing1, 5 swing2; 0 locked, 1 limited, 2 free).
UA3_API void ua3_d6_set_motion( uint64_t id, int axis, int motion )
{
	StateSharedGuard stateLock;
	PxScene* scene = nullptr;
	if ( PxD6Joint* d6 = d6_of( id, &scene ) )
	{
		SceneWriteGuard sceneLock( scene );
		d6->setMotion( static_cast<PxD6Axis::Enum>( axis ), static_cast<PxD6Motion::Enum>( motion ) );
	}
}

// A limit's softness: stiffness > 0 makes it a spring. Negative angular contact distances
// request the SDK default; zero is an explicit zero pad.
UA3_API void ua3_d6_set_linear_limit( uint64_t id, float extent, float stiffness, float damping, float restitution, float bounceThreshold,
									  float contactDistance )
{
	StateSharedGuard stateLock;
	PxScene* scene = nullptr;
	PxD6Joint* d6 = d6_of( id, &scene );
	if ( d6 == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( scene );
	PxJointLinearLimit limit = stiffness > 0.0f ? PxJointLinearLimit( extent, PxSpring( stiffness, damping ) )
												: PxJointLinearLimit( s_physics->getTolerancesScale(), extent, PxMax( contactDistance, 0.0f ) );
	limit.restitution = restitution;
	limit.bounceThreshold = bounceThreshold;
	d6->setDistanceLimit( limit );
}

UA3_API void ua3_d6_set_twist_limit( uint64_t id, float lower, float upper, float stiffness, float damping, float restitution, float bounceThreshold,
									 float contactDistance )
{
	StateSharedGuard stateLock;
	PxScene* scene = nullptr;
	PxD6Joint* d6 = d6_of( id, &scene );
	if ( d6 == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( scene );
	PxJointAngularLimitPair limit = stiffness > 0.0f ? PxJointAngularLimitPair( lower, upper, PxSpring( stiffness, damping ) )
													 : PxJointAngularLimitPair( lower, upper, contact_distance( contactDistance ) );
	limit.restitution = restitution;
	limit.bounceThreshold = bounceThreshold;
	d6->setTwistLimit( limit );
}

UA3_API void ua3_d6_set_swing_limit( uint64_t id, float yAngle, float zAngle, float stiffness, float damping, float restitution, float bounceThreshold,
									 float contactDistance )
{
	StateSharedGuard stateLock;
	PxScene* scene = nullptr;
	PxD6Joint* d6 = d6_of( id, &scene );
	if ( d6 == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( scene );
	PxJointLimitCone limit = stiffness > 0.0f ? PxJointLimitCone( yAngle, zAngle, PxSpring( stiffness, damping ) )
											  : PxJointLimitCone( yAngle, zAngle, contact_distance( contactDistance ) );
	limit.restitution = restitution;
	limit.bounceThreshold = bounceThreshold;
	d6->setSwingLimit( limit );
}

// Unity's joint projection (ConfigurableJoint.projectionMode, CharacterJoint.enableProjection):
// the joint's projection flag with its distance and angle (radians) as PhysX's tolerances.
UA3_API void ua3_d6_set_projection( uint64_t id, int enabled, float linearTolerance, float angularTolerance )
{
	StateSharedGuard stateLock;
	PxScene* scene = nullptr;
	if ( PxD6Joint* d6 = d6_of( id, &scene ) )
	{
		SceneWriteGuard sceneLock( scene );
		d6->setProjectionLinearTolerance( PxMax( linearTolerance, 0.0f ) );
		d6->setProjectionAngularTolerance( PxClamp( angularTolerance, 0.0f, PxPi ) );
		d6->setConstraintFlag( PxConstraintFlag::ePROJECTION, enabled != 0 );
	}
}

// Drives: 0 x, 1 y, 2 z, 3 swing, 4 twist, 5 slerp. acceleration: bit 0 an acceleration drive; on
// the twist drive, bit 1 extends the solver limits beyond (-pi, pi], bit 2 enables free spin.
UA3_API void ua3_d6_set_drive( uint64_t id, int index, float stiffness, float damping, float forceLimit, int acceleration )
{
	StateSharedGuard stateLock;
	PxScene* scene = nullptr;
	if ( PxD6Joint* d6 = d6_of( id, &scene ) )
	{
		SceneWriteGuard sceneLock( scene );
		PxD6JointDrive drive( stiffness, damping, forceLimit, ( acceleration & 1 ) != 0 );
		if ( index == PxD6Drive::eTWIST && ( acceleration & 4 ) != 0 )
			drive.flags |= PxD6JointDriveFlag::eFREE_SPIN;
		d6->setDrive( static_cast<PxD6Drive::Enum>( index ), drive );
		if ( index == PxD6Drive::eTWIST )
		{
			d6->setConstraintFlag( PxConstraintFlag::eENABLE_EXTENDED_LIMITS, ( acceleration & 2 ) != 0 );
		}
	}
}

UA3_API void ua3_d6_set_drive_target( uint64_t id, ua3_vec3 positionIn, ua3_quat rotationIn, ua3_vec3 linearIn, ua3_vec3 angularIn )
{
	StateSharedGuard stateLock;
	PxScene* scene = nullptr;
	if ( PxD6Joint* d6 = d6_of( id, &scene ) )
	{
		SceneWriteGuard sceneLock( scene );
		PxQuat q = rotationIn;
		d6->setDrivePosition( PxTransform( positionIn, safe_normalized_quat( q ) ) );
		d6->setDriveVelocity( linearIn, angularIn );
	}
}

// The twist angle and its speed (actor1 relative to actor0 about the frame's x axis).
UA3_API void ua3_d6_twist( uint64_t id, float* angle, float* velocity )
{
	*angle = 0.0f;
	*velocity = 0.0f;
	StateSharedGuard stateLock;
	PxScene* scene = nullptr;
	PxD6Joint* d6 = d6_of( id, &scene );
	if ( d6 == nullptr )
	{
		return;
	}
	SceneReadGuard sceneLock( scene );
	*angle = d6->getTwistAngle();
	PxRigidActor* actors[2];
	d6->getActors( actors[0], actors[1] );
	PxVec3 w0( 0.0f ), w1( 0.0f );
	if ( actors[0] != nullptr && actors[0]->is<PxRigidBody>() )
	{
		w0 = actors[0]->is<PxRigidBody>()->getAngularVelocity();
	}
	if ( actors[1] != nullptr && actors[1]->is<PxRigidBody>() )
	{
		w1 = actors[1]->is<PxRigidBody>()->getAngularVelocity();
	}
	PxTransform frame0 = d6->getLocalPose( PxJointActorIndex::eACTOR0 );
	PxTransform pose0 = actors[0] != nullptr ? actors[0]->getGlobalPose() : PxTransform( PxIdentity );
	PxVec3 axis = ( pose0.q * frame0.q ).getBasisVector0().getNormalized();
	*velocity = ( w1 - w0 ).dot( axis );
}

UA3_API void ua3_distance_set( uint64_t id, float minDistance, float maxDistance, float tolerance, float stiffness, float damping )
{
	StateSharedGuard stateLock;
	PxScene* scene = nullptr;
	PxJoint* joint = joint_of( id, &scene );
	PxDistanceJoint* distance = joint != nullptr ? joint->is<PxDistanceJoint>() : nullptr;
	if ( distance == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( scene );
	distance->setMinDistance( minDistance );
	distance->setMaxDistance( maxDistance );
	distance->setTolerance( tolerance );
	distance->setStiffness( stiffness );
	distance->setDamping( damping );
	distance->setDistanceJointFlags( PxDistanceJointFlag::eMAX_DISTANCE_ENABLED | PxDistanceJointFlag::eMIN_DISTANCE_ENABLED |
									 PxDistanceJointFlag::eSPRING_ENABLED );
}


// ----------------------------------------------------------------------------- vehicle api

// A wheel as the vehicle uses it: positions relative to the body's center of mass in body axes.
struct ua3_wheel_def
{
	ua3_vec3 centre;     // the wheel's centre at rest (zero jounce)
	ua3_vec3 travel;     // the suspension's travel direction (down)
	ua3_vec3 forcePoint; // where suspension and tire forces apply
	float radius, mass, dampingRate;
	float spring, damper, maxCompression, maxDroop, sprungMass;
	float forward[5], sideways[5];
	uint32_t layerMask;
	int enabled;
};

struct ua3_wheel_state
{
	int grounded;
	float omega;  // the corrected rotation speed (rad/s), as rpm reports it
	float jounce;
	float steer;
	float rotationAngle;
	uint64_t shape;
	ua3_vec3 point, normal;
	float force;
	ua3_vec3 forwardDir, sidewaysDir;
	float forwardSlip, sidewaysSlip;
	float rawOmega; // the wheel's own rotation speed (rad/s)
};

// A PhysX vehicle (PxVehicleNoDrive) on a dynamic body with a number of wheels; 0 when it cannot.
UA3_API uint64_t ua3_vehicle_create( uint64_t body, int wheels )
{
	if ( wheels <= 0 || wheels > PX_MAX_NB_WHEELS )
	{
		return 0;
	}
	StateUniqueGuard stateLock;
	if ( !stateLock ) return 0;
	PxRigidDynamic* actor = dynamic_of( body );
	World* world = actor != nullptr ? world_of_actor( actor ) : nullptr;
	if ( world == nullptr )
	{
		return 0;
	}
	SceneWriteGuard sceneLock( world->scene );
	Vehicle* v = new Vehicle();
	v->world = world;
	v->actor = actor;
	v->wheels = static_cast<PxU32>( wheels );
	v->curves.resize( v->wheels );
	PxVehicleWheelsSimData* data = PxVehicleWheelsSimData::allocate( v->wheels );
	for ( PxU32 i = 0; i < v->wheels; ++i )
	{
		data->setWheelShapeMapping( i, -1 );
		PxVehicleWheelData wheel;
		wheel.mRadius = 0.5f;
		wheel.mMass = 20.0f;
		wheel.mMOI = 2.5f;
		data->setWheelData( i, wheel );
		PxVehicleSuspensionData suspension;
		suspension.mMaxCompression = 0.15f;
		suspension.mMaxDroop = 0.15f;
		suspension.mSprungMass = 1.0f;
		data->setSuspensionData( i, suspension );
		data->setTireData( i, PxVehicleTireData() );
		data->setSuspTravelDirection( i, PxVec3( 0.0f, -1.0f, 0.0f ) );
	}
	data->setSubStepCount( 5.0f, 5, 1 );
	v->drive = PxVehicleNoDrive::allocate( v->wheels );
	v->drive->setup( s_physics, actor, *data );
	data->free();
	v->drive->mWheelsDynData.setTireForceShaderFunction( unity_tire );
	for ( PxU32 i = 0; i < v->wheels; ++i )
	{
		v->drive->mWheelsDynData.setTireForceShaderData( i, &v->curves[i] );
	}
	// No setToRestState: it would zero the body's velocity (the wheels start at rest anyway).
	world->vehicles.push_back( v );
	s_vehicles.insert( v );
	return pack( v );
}

UA3_API void ua3_vehicle_destroy( uint64_t id )
{
	StateUniqueGuard stateLock;
	if ( !stateLock ) return;
	if ( Vehicle* v = vehicle_of( id ) )
	{
		SceneWriteGuard sceneLock( v->world != nullptr ? v->world->scene : nullptr );
		release_vehicle( v );
	}
}

// The wheels' set-up for the coming step, the substeps, and whether the suspensions limit their
// expansion speed.
UA3_API void ua3_vehicle_configure( uint64_t id, const ua3_wheel_def* wheels, int count, float threshold, int below, int above, int expansionLimited )
{
	StateSharedGuard stateLock;
	Vehicle* v = vehicle_of( id );
	if ( v == nullptr || static_cast<PxU32>( count ) != v->wheels )
	{
		return;
	}
	SceneWriteGuard sceneLock( v->world != nullptr ? v->world->scene : nullptr );
	PxVehicleWheelsSimData& data = v->drive->mWheelsSimData;
	uint64_t actor = pack( v->actor );
	for ( PxU32 i = 0; i < v->wheels; ++i )
	{
		const ua3_wheel_def& w = wheels[i];
		PxVehicleWheelData wheel;
		wheel.mRadius = w.radius;
		wheel.mMass = w.mass;
		wheel.mMOI = 0.5f * w.mass * w.radius * w.radius;
		wheel.mDampingRate = w.dampingRate;
		wheel.mMaxBrakeTorque = 0.0f;
		wheel.mMaxHandBrakeTorque = 0.0f;
		wheel.mMaxSteer = PxPi;
		data.setWheelData( i, wheel );
		PxVehicleSuspensionData suspension;
		suspension.mSpringStrength = w.spring;
		suspension.mSpringDamperRate = w.damper;
		suspension.mMaxCompression = w.maxCompression;
		suspension.mMaxDroop = w.maxDroop;
		suspension.mSprungMass = w.sprungMass;
		data.setSuspensionData( i, suspension );
		data.setSuspTravelDirection( i, w.travel );
		data.setWheelCentreOffset( i, w.centre );
		data.setSuspForceAppPointOffset( i, w.forcePoint );
		data.setTireForceAppPointOffset( i, w.forcePoint );
		data.setSceneQueryFilterData( i, PxFilterData( w.layerMask, static_cast<PxU32>( actor ), static_cast<PxU32>( actor >> 32 ), 0 ) );
		std::memcpy( v->curves[i].forward, w.forward, sizeof( w.forward ) );
		std::memcpy( v->curves[i].sideways, w.sideways, sizeof( w.sideways ) );
		if ( w.enabled )
		{
			if ( data.getIsWheelDisabled( i ) )
			{
				data.enableWheel( i );
			}
		}
		else if ( !data.getIsWheelDisabled( i ) )
		{
			v->drive->setDriveTorque( i, 0.0f );
			// Measured on Unity 6000.0.71f1: disabling a wheel on a live vehicle does not zero
			// mWheelSpeeds[i] (WheelCollider.rpm returns 0 while disabled, and re-enabling
			// resumes the native wheel spin). PhysX is always built with NDEBUG.
			data.disableWheel( i );
		}
	}
	data.setSubStepCount( threshold, static_cast<PxU32>( PxMax( below, 1 ) ), static_cast<PxU32>( PxMax( above, 1 ) ) );
	PxVehicleWheelsSimFlags flags = data.getFlags();
	if ( expansionLimited )
	{
		flags |= PxVehicleWheelsSimFlag::eLIMIT_SUSPENSION_EXPANSION_VELOCITY;
	}
	else
	{
		flags &= ~PxVehicleWheelsSimFlags( PxVehicleWheelsSimFlag::eLIMIT_SUSPENSION_EXPANSION_VELOCITY );
	}
	data.setFlags( flags );
}

struct ua3_wheel_input
{
	float motorTorque;
	float brakeTorque;
	float steer;
	int enabled;
};
static_assert( sizeof( ua3_wheel_input ) == 16, "ua3_wheel_input is 16 bytes" );

UA3_API void ua3_vehicle_set_all_inputs( uint64_t id, const ua3_wheel_input* inputs, int count )
{
	if ( inputs == nullptr || count <= 0 )
	{
		return;
	}
	StateSharedGuard stateLock;
	Vehicle* v = vehicle_of( id );
	if ( v == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( v->world != nullptr ? v->world->scene : nullptr );
	PxU32 n = PxMin( static_cast<PxU32>( count ), v->wheels );
	for ( PxU32 i = 0; i < n; ++i )
	{
		if ( !inputs[i].enabled || v->drive->mWheelsSimData.getIsWheelDisabled( i ) )
		{
			continue;
		}
		v->drive->setDriveTorque( i, inputs[i].motorTorque );
		v->drive->setBrakeTorque( i, inputs[i].brakeTorque );
		v->drive->setSteerAngle( i, inputs[i].steer );
	}
}

UA3_API void ua3_vehicle_set_wheel_speed( uint64_t id, int index, float omega )
{
	StateSharedGuard stateLock;
	Vehicle* v = vehicle_of( id );
	if ( v != nullptr && index >= 0 && static_cast<PxU32>( index ) < v->wheels )
	{
		SceneWriteGuard sceneLock( v->world != nullptr ? v->world->scene : nullptr );
		v->drive->mWheelsDynData.setWheelRotationSpeed( static_cast<PxU32>( index ), omega );
	}
}

// All wheels' states after the last step in one call; returns the number of simulated wheel
// results (0 before the vehicle ever stepped).
UA3_API int ua3_vehicle_get_all_states( uint64_t id, ua3_wheel_state* states, int count )
{
	if ( states == nullptr || count <= 0 )
	{
		return 0;
	}
	std::memset( states, 0, sizeof( ua3_wheel_state ) * static_cast<size_t>( count ) );
	StateSharedGuard stateLock;
	Vehicle* v = vehicle_of( id );
	if ( v == nullptr )
	{
		return 0;
	}
	SceneReadGuard sceneLock( v->world != nullptr ? v->world->scene : nullptr );
	PxU32 n = PxMin( static_cast<PxU32>( count ), v->wheels );
	const auto* dyn4 = v->drive->mWheelsDynData.getWheel4DynData();
	PxU32 simulatedCount = v->simulated ? static_cast<PxU32>( v->results.size() ) : 0;
	for ( PxU32 i = 0; i < n; ++i )
	{
		ua3_wheel_state& s = states[i];
		s.omega = v->drive->mWheelsDynData.getWheelRotationSpeed( i );
		s.rawOmega = dyn4[i >> 2].mWheelSpeeds[i & 3];
		s.rotationAngle = v->drive->mWheelsDynData.getWheelRotationAngle( i );
		if ( i >= simulatedCount )
		{
			continue;
		}
		const PxWheelQueryResult& r = v->results[i];
		s.grounded = r.isInAir ? 0 : 1;
		s.jounce = r.suspJounce;
		s.steer = r.steerAngle;
		s.shape = pack( r.tireContactShape );
		s.point = ua3_vec3( r.tireContactPoint );
		s.normal = ua3_vec3( r.tireContactNormal );
		s.force = r.suspSpringForce;
		s.forwardDir = ua3_vec3( r.tireLongitudinalDir );
		s.sidewaysDir = ua3_vec3( r.tireLateralDir );
		s.forwardSlip = r.longitudinalSlip;
		s.sidewaysSlip = r.lateralSlip;
	}
	return static_cast<int>( simulatedCount );
}

// PhysX's sprung masses of wheels (positions relative to anything, the center of mass in the same
// frame), gravity along y.
UA3_API void ua3_sprung_masses( int count, const ua3_vec3* positions, ua3_vec3 centreIn, float mass, float* masses )
{
	if ( count <= 0 || count > PX_MAX_NB_WHEELS )
	{
		return;
	}
	PxVec3 p[PX_MAX_NB_WHEELS];
	for ( int i = 0; i < count; ++i )
	{
		p[i] = positions[i];
	}
	PxVehicleComputeSprungMasses( static_cast<PxU32>( count ), p, centreIn, mass, 1, masses );
}

// Frozen rotations (Unity's FreezeRotationX/Y/Z: lock bits 8, 16, 32) also make the inertia about
// those axes infinite, so that code integrating the body itself (vehicles) does not turn it
// (measured). The mass-space axes are taken as the body's.
UA3_API void ua3_body_freeze_inertia( uint64_t id, int locks )
{
	if ( ( locks & 56 ) == 0 )
	{
		return;
	}
	StateSharedGuard stateLock;
	PxRigidDynamic* body = dynamic_of( id );
	if ( body == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( body->getScene() );
	PxVec3 inertia = body->getMassSpaceInertiaTensor();
	if ( locks & 8 )
	{
		inertia.x = 0.0f;
	}
	if ( locks & 16 )
	{
		inertia.y = 0.0f;
	}
	if ( locks & 32 )
	{
		inertia.z = 0.0f;
	}
	body->setMassSpaceInertiaTensor( inertia );
}

// -------------------------------------------------------------------------- character controllers

struct ua3_cct_def
{
	ua3_vec3 position; // the capsule's centre
	float radius;
	float height; // between the caps' centres
	float contactOffset;
	float stepOffset;
	float slopeLimit; // the cosine of the steepest walkable slope
	int climbingMode; // PxCapsuleClimbingMode
	int nonWalkableMode; // PxControllerNonWalkableMode
	float density;
	float scaleCoeff;
	float volumeGrowth;
	uint64_t categoryBits;
	uint64_t maskBits;
	float friction;
	float restitution;
	uint64_t material;
	float staticFriction;
	int detectCollisions; // 0: bodies and other controllers pass through it
	int layerFlags; // LayerOverride
	int layerPriority; // Collider.layerOverridePriority
};

// A capsule controller in a world's controller manager; its kinematic actor's shape carries the
// layer's filter like a collider's shape (queries and triggers find it).
UA3_API uint64_t ua3_cct_create( uint32_t id, const ua3_cct_def* def )
{
	if ( def == nullptr ) return 0;
	StateUniqueGuard stateLock;
	if ( !stateLock ) return 0;
	World* world = world_of( id );
	if ( world == nullptr )
	{
		return 0;
	}
	SceneWriteGuard sceneLock( world->scene );
	if ( world->controllers == nullptr )
	{
		world->controllers = PxCreateControllerManager( *world->scene );
		if ( world->controllers == nullptr )
		{
			return 0;
		}
	}
	PxMaterial* mat = material_locked( def->staticFriction, def->friction, def->restitution, def->material );
	if ( mat == nullptr )
	{
		return 0;
	}
	Character* c = new Character();
	c->world = world;
	PxCapsuleControllerDesc desc;
	PxVec3 position = def->position;
	desc.position = PxExtendedVec3( position.x, position.y, position.z );
	desc.radius = PxMax( def->radius, 1e-4f );
	desc.height = PxMax( def->height, 1e-4f );
	desc.contactOffset = PxMax( def->contactOffset, 1e-4f );
	desc.stepOffset = PxMax( def->stepOffset, 0.0f );
	desc.slopeLimit = PxMax( def->slopeLimit, 0.0f );
	desc.climbingMode = static_cast<PxCapsuleClimbingMode::Enum>( def->climbingMode );
	desc.nonWalkableMode = static_cast<PxControllerNonWalkableMode::Enum>( def->nonWalkableMode );
	desc.density = def->density;
	desc.scaleCoeff = def->scaleCoeff;
	desc.volumeGrowth = def->volumeGrowth;
	desc.upDirection = PxVec3( 0.0f, 1.0f, 0.0f );
	desc.material = mat;
	desc.reportCallback = c;
	desc.userData = c;
	PxController* controller = desc.isValid() ? world->controllers->createController( desc ) : nullptr;
	if ( controller == nullptr )
	{
		delete c;
		return 0;
	}
	c->controller = static_cast<PxCapsuleController*>( controller );
	PxRigidDynamic* actor = controller->getActor();
	actor->getShapes( &c->shape, 1 );
	ShapeInfo* i = new ShapeInfo{ 1.0f, true, true, 0, ( def->layerFlags & ( LayerOverride | LayerModifiable | LayerContactReports ) ) | ( def->detectCollisions ? 0 : LayerNoContacts ), world->scene };
	c->shape->userData = i;
	c->shape->setSimulationFilterData( PxFilterData( static_cast<PxU32>( def->categoryBits ), static_cast<PxU32>( def->maskBits ), 0, static_cast<PxU32>( def->layerPriority ) ) );
	set_filter_flags( c->shape );
	c->shape->setQueryFilterData( query_data( static_cast<PxU32>( def->categoryBits ), actor, false ) );
	refilter( c->shape );
	s_shapes.insert( c->shape );
	s_characters.insert( c );
	return pack( c );
}

UA3_API void ua3_cct_destroy( uint64_t id )
{
	StateUniqueGuard stateLock;
	if ( !stateLock ) return;
	Character* c = character_of( id );
	if ( c != nullptr )
	{
		SceneWriteGuard sceneLock( c->world != nullptr ? c->world->scene : nullptr );
		release_character( c );
	}
}

UA3_API uint64_t ua3_cct_shape( uint64_t id )
{
	StateSharedGuard stateLock;
	Character* c = character_of( id );
	return c != nullptr ? pack( c->shape ) : 0;
}

UA3_API void ua3_cct_set_filter( uint64_t id, uint64_t categoryBits, uint64_t maskBits, int detectCollisions, int layerFlags, int layerPriority )
{
	StateSharedGuard stateLock;
	Character* c = character_of( id );
	if ( c == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( c->world != nullptr ? c->world->scene : nullptr );
	PxFilterData before = c->shape->getSimulationFilterData();
	info( c->shape )->layers = ( layerFlags & ( LayerOverride | LayerModifiable | LayerContactReports ) ) | ( detectCollisions ? 0 : LayerNoContacts );
	PxFilterData data = c->shape->getSimulationFilterData();
	data.word0 = static_cast<PxU32>( categoryBits );
	data.word1 = static_cast<PxU32>( maskBits );
	data.word3 = static_cast<PxU32>( layerPriority );
	c->shape->setSimulationFilterData( data );
	set_filter_flags( c->shape );
	c->shape->setQueryFilterData( query_data( static_cast<PxU32>( categoryBits ), c->controller->getActor(), false ) );
	refilter( c->shape );
	if ( filter_changed( before, c->shape->getSimulationFilterData() ) ) invalidate_controllers( c->world );
}

// The capsule's dimensions and walking settings (PhysX keeps the centre where it is).
UA3_API void ua3_cct_configure( uint64_t id, float radius, float height, float contactOffset, float stepOffset, float slopeLimit )
{
	StateSharedGuard stateLock;
	Character* c = character_of( id );
	if ( c == nullptr )
	{
		return;
	}
	SceneWriteGuard sceneLock( c->world != nullptr ? c->world->scene : nullptr );
	PxCapsuleController* cct = c->controller;
	if ( cct->getRadius() != PxMax( radius, 1e-4f ) )
	{
		cct->setRadius( PxMax( radius, 1e-4f ) );
	}
	if ( cct->getHeight() != PxMax( height, 1e-4f ) )
	{
		cct->setHeight( PxMax( height, 1e-4f ) );
	}
	cct->setContactOffset( PxMax( contactOffset, 1e-4f ) );
	cct->setStepOffset( PxMax( stepOffset, 0.0f ) );
	cct->setSlopeLimit( PxMax( slopeLimit, 0.0f ) );
}

UA3_API void ua3_cct_set_position( uint64_t id, ua3_vec3 positionIn )
{
	StateSharedGuard stateLock;
	Character* c = character_of( id );
	if ( c != nullptr )
	{
		SceneWriteGuard sceneLock( c->world != nullptr ? c->world->scene : nullptr );
		PxVec3 p = positionIn;
		c->controller->setPosition( PxExtendedVec3( p.x, p.y, p.z ) );
	}
}

UA3_API ua3_vec3 ua3_cct_position( uint64_t id )
{
	StateSharedGuard stateLock;
	Character* c = character_of( id );
	if ( c == nullptr )
	{
		return PxVec3( 0.0f );
	}
	SceneReadGuard sceneLock( c->world != nullptr ? c->world->scene : nullptr );
	PxExtendedVec3 p = c->controller->getPosition();
	return PxVec3( static_cast<float>( p.x ), static_cast<float>( p.y ), static_cast<float>( p.z ) );
}

// Moves the controller; returns PhysX's collision flags (sides 1, up 2, down 4, as Unity's
// CollisionFlags) and keeps the touched shapes for ua3_cct_hits.
UA3_API int ua3_cct_move( uint64_t id, ua3_vec3 displacementIn, float minDistance, float elapsedTime, int overlapRecovery )
{
	StateSharedGuard stateLock;
	Character* c = character_of( id );
	if ( c == nullptr )
	{
		return 0;
	}
	SceneWriteGuard sceneLock( c->world != nullptr ? c->world->scene : nullptr );
	if ( c->filterRevision != c->world->controllerFilterRevision )
	{
		c->controller->invalidateCache();
		c->filterRevision = c->world->controllerFilterRevision;
	}
	PxVec3 displacement = displacementIn;
	c->hits.clear();
	c->world->controllers->setOverlapRecoveryModule( overlapRecovery != 0 );
	// Every layer passes the query mask; the pre-filter applies the layer rule.
	PxFilterData data( ~0u, 0, 0, 0 );
	PxControllerFilters filters( &data, c, c );
	filters.mFilterFlags = PxQueryFlag::eSTATIC | PxQueryFlag::eDYNAMIC | PxQueryFlag::ePREFILTER;
	PxControllerCollisionFlags flags = c->controller->move( displacement, minDistance, elapsedTime, filters );
	return static_cast<int>( static_cast<PxU8>( flags ) );
}

UA3_API int ua3_cct_hits( uint64_t id, ua3_cct_hit* out, int capacity )
{
	StateSharedGuard stateLock;
	Character* c = character_of( id );
	if ( c == nullptr )
	{
		return 0;
	}
	SceneReadGuard sceneLock( c->world != nullptr ? c->world->scene : nullptr );
	const int count = static_cast<int>( c->hits.size() );
	const int toCopy = count < capacity ? count : capacity;
	if ( out != nullptr && toCopy > 0 )
	{
		std::memcpy( out, c->hits.data(), static_cast<size_t>( toCopy ) * sizeof( ua3_cct_hit ) );
	}
	return count;
}
