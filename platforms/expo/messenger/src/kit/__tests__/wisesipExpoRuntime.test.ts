// The app's tests can use the classes of wisesip-expo at runtime (the module sits outside the app, beside it).
import { MessageFailure, PhoneException } from 'wisesip-expo/src/types';

test('theModuleErrorClassesLoadInTheAppTests', () => {
  expect(new PhoneException('invalidArgument')).toBeInstanceOf(Error);
  expect(new MessageFailure('gone', 404).status).toBe(404);
});
