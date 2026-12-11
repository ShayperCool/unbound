#pragma once
#import <Foundation/Foundation.h>
#import "../UnityAppController.h"

@interface UnityFramework : NSObject
+ (instancetype)getInstance;
- (UnityAppController*)appController;
@end
