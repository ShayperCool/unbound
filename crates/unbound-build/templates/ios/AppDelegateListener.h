#pragma once
#import <Foundation/Foundation.h>
#import <UIKit/UIKit.h>

extern NSString* const kUnityDidReceiveLocalNotification;
extern NSString* const kUnityDidReceiveRemoteNotification;
extern NSString* const kUnityDidRegisterForRemoteNotificationsWithDeviceToken;
extern NSString* const kUnityDidFailToRegisterForRemoteNotificationsWithError;
extern NSString* const kUnityOnOpenURL;
extern NSString* const kUnityWillFinishLaunchingWithOptions;
extern NSString* const kUnityDidFinishLaunchingWithOptions;

@protocol AppDelegateListener <NSObject>
@optional
- (void)didReceiveLocalNotification:(NSNotification*)notification;
- (void)didReceiveRemoteNotification:(NSNotification*)notification;
- (void)didRegisterForRemoteNotificationsWithDeviceToken:(NSNotification*)notification;
- (void)didFailToRegisterForRemoteNotificationsWithError:(NSNotification*)notification;
- (void)onOpenURL:(NSNotification*)notification;
- (void)applicationWillFinishLaunchingWithOptions:(NSNotification*)notification;
- (void)applicationDidFinishLaunchingWithOptions:(NSNotification*)notification;
@end

#ifdef __cplusplus
extern "C" {
#endif
void UnityRegisterAppDelegateListener(id<AppDelegateListener> obj);
void UnityUnregisterAppDelegateListener(id<AppDelegateListener> obj);
#ifdef __cplusplus
}
#endif
