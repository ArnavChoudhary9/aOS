//! The runtime that aOS userspace programs link. So far it holds only the
//! system calls; the rest (entry point, heap, panic handler) comes in phase
//! 3.2.

#![no_std]

pub mod sys;
