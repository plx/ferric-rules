; Older rules have the patterns of the late ones, so all matches are there at once,
; also for a condition with a test CE. `none` passes nothing on, not even to its
; second test, and no constraint runs again where a rule has the `$?` elsewhere.
(deffunction called (?x) (printout t "[" ?x "]") TRUE)
(deftemplate t (multislot s) (multislot m))
(defrule known (b ?) (l ?x $?) => (printout t "known " ?x crlf))
(defrule calls (m ?x&:(called ?x) $? ?) => (printout t "calls " ?x crlf))
(defrule members (t (s ? $?) (m $? ?x&:(called ?x) $?)) => (printout t "members " ?x crlf))
(deffacts d (b 0) (b 1) (b 2) (l 1 5) (l 2 3) (m 1 2) (m 2 1) (t (s 1 2) (m 1 2)))
